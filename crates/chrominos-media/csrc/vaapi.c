/* H.264 decoding on the GPU: libavcodec parses the stream and VA-API
 * decodes it (ADR-0082). libavcodec's structures change between its major
 * versions, so they are read here, compiled against the headers of the
 * library linked with; `vaapi.rs` sees only plain values. */
#include <libavcodec/avcodec.h>
#include <libavutil/hwcontext.h>
#include <libavutil/hwcontext_drm.h>
#include <libavutil/hwcontext_vaapi.h>
#include <libavutil/log.h>
#include <libavutil/mem.h>
#include <stdatomic.h>
#include <stdint.h>
#include <string.h>

/* Surfaces besides those the stream refers to and reorders: six pictures
 * decoded ahead and the one shown, four the window and the compositor hold,
 * and some to spare. Not more: UVD 3.1 wants them in a part of the GPU's
 * memory of 256 MB, which the compositor uses too. */
#define EXTRA_SURFACES 16

struct ChrPlanes {
    uint64_t modifier;
    int32_t fd[2];
    uint32_t offset[2];
    uint32_t stride[2];
};

void *chr_va_device(const char *node) {
    AVBufferRef *dev = NULL;
    av_log_set_level(AV_LOG_FATAL);
    return av_hwdevice_ctx_create(&dev, AV_HWDEVICE_TYPE_VAAPI, node, NULL, 0) < 0 ? NULL : dev;
}

/* Only surfaces: where the GPU does not take the stream, decoding fails
 * rather than going on in software here. */
static enum AVPixelFormat pick(AVCodecContext *c, const enum AVPixelFormat *f) {
    for (; *f != AV_PIX_FMT_NONE; f++) {
        AVBufferRef *frames = NULL;
        if (*f != AV_PIX_FMT_VAAPI) continue;
        /* libavcodec would count 16 reference pictures whatever the stream
         * says. */
        if (avcodec_get_hw_frames_parameters(c, c->hw_device_ctx, *f, &frames) < 0) break;
        ((AVHWFramesContext *)frames->data)->initial_pool_size = FFMAX(c->refs, 1) + c->has_b_frames + 1 + EXTRA_SURFACES;
        if (av_hwframe_ctx_init(frames) < 0) {
            av_buffer_unref(&frames);
            break;
        }
        av_buffer_unref(&c->hw_frames_ctx);
        c->hw_frames_ctx = frames;
        return *f;
    }
    return AV_PIX_FMT_NONE;
}

/* Keeps the number of the surface the next picture is decoded into. */
static int get_buffer(AVCodecContext *c, AVFrame *f, int flags) {
    int r = avcodec_default_get_buffer2(c, f, flags);
    if (r >= 0 && f->format == AV_PIX_FMT_VAAPI) *(VASurfaceID *)c->opaque = (VASurfaceID)(uintptr_t)f->data[3];
    return r;
}

/* Waits for the GPU to finish what it was given. 0, or an error. */
static int finish(AVCodecContext *c) {
    VASurfaceID *last = c->opaque;
    VAStatus status = VA_STATUS_SUCCESS;
    if (*last != VA_INVALID_SURFACE) {
        AVHWDeviceContext *device = (AVHWDeviceContext *)c->hw_device_ctx->data;
        status = vaSyncSurface(((AVVAAPIDeviceContext *)device->hwctx)->display, *last);
        *last = VA_INVALID_SURFACE;
    }
    return status == VA_STATUS_SUCCESS ? 0 : AVERROR_EXTERNAL;
}

void chr_va_close(void *d) {
    AVCodecContext *c = d;
    av_freep(&c->opaque);
    avcodec_free_context(&c);
}

/* `headers`: the parameter sets, in Annex B form. `reorder`: how many
 * pictures are held for reordering at least, where more is known of it
 * than the parameter sets say. */
void *chr_va_open(void *device, const uint8_t *headers, size_t len, int reorder) {
    const AVCodec *codec = avcodec_find_decoder(AV_CODEC_ID_H264);
    AVCodecContext *c = codec ? avcodec_alloc_context3(codec) : NULL;
    if (!c) return NULL;
    c->hw_device_ctx = av_buffer_ref(device);
    c->get_format = pick;
    c->get_buffer2 = get_buffer;
    c->opaque = av_malloc(sizeof(VASurfaceID));
    if (!c->opaque) goto fail;
    *(VASurfaceID *)c->opaque = VA_INVALID_SURFACE;
    c->thread_count = 1;
    c->pkt_timebase = (AVRational){1, 1000000};
    c->extradata = av_mallocz(len + AV_INPUT_BUFFER_PADDING_SIZE);
    if (!c->hw_device_ctx || !c->extradata) goto fail;
    memcpy(c->extradata, headers, len);
    c->extradata_size = (int)len;
    if (avcodec_open2(c, codec, NULL) < 0) goto fail;
    if (c->has_b_frames < reorder) c->has_b_frames = reorder;
    return c;
fail:
    av_freep(&c->opaque);
    avcodec_free_context(&c);
    return NULL;
}

/* How many pictures are held for reordering. Where the stream does not
 * say, libavcodec learns it, and loses a picture each time this grows. */
int chr_va_reorder(const void *d) {
    return ((const AVCodecContext *)d)->has_b_frames;
}

/* Gives one sample, or with no data the end of the stream, and waits until
 * the GPU has decoded it. 0, or an error. Every picture ready must have been received before. */
int chr_va_send(void *d, const uint8_t *data, size_t len, int64_t pts) {
    AVPacket *p;
    int r;
    if (!data) return avcodec_send_packet(d, NULL);
    p = av_packet_alloc();
    if (!p) return AVERROR(ENOMEM);
    r = av_new_packet(p, (int)len); /* padded, as the parser needs */
    if (r >= 0) {
        memcpy(p->data, data, len);
        p->pts = pts;
        r = avcodec_send_packet(d, p);
        if (r >= 0) r = finish(d);
    }
    av_packet_free(&p);
    return r;
}

/* The next picture: 1 and its frame, 0 where none is ready, or an error. */
int chr_va_receive(void *d, void **out, int64_t *pts, uint32_t *w, uint32_t *h, uint64_t *pool, uint32_t *surface) {
    static atomic_uintptr_t pools = 0;
    AVFrame *f = av_frame_alloc();
    AVHWFramesContext *frames;
    int r;
    if (!f) return AVERROR(ENOMEM);
    r = avcodec_receive_frame(d, f);
    if (r < 0) {
        av_frame_free(&f);
        return r == AVERROR(EAGAIN) || r == AVERROR_EOF ? 0 : r;
    }
    if (f->format != AV_PIX_FMT_VAAPI || !f->hw_frames_ctx) {
        av_frame_free(&f);
        return AVERROR(ENOSYS);
    }
    frames = (AVHWFramesContext *)f->hw_frames_ctx->data;
    /* Surface numbers are used again once their pool is gone; the pool's
     * own number never is. */
    if (!frames->user_opaque) frames->user_opaque = (void *)(atomic_fetch_add(&pools, 1) + 1);
    *pool = (uint64_t)(uintptr_t)frames->user_opaque;
    *surface = (uint32_t)(uintptr_t)f->data[3];
    *pts = f->pts;
    *w = (uint32_t)f->width;
    *h = (uint32_t)f->height;
    *out = f;
    return 1;
}

void chr_va_free(void *frame) {
    AVFrame *f = frame;
    av_frame_free(&f);
}

/* The surface's two NV12 planes as dma-bufs, once it is decoded. The file
 * descriptors are the returned mapping's: free it with `chr_va_free`. */
void *chr_va_export(const void *frame, struct ChrPlanes *out) {
    AVFrame *m = av_frame_alloc();
    const AVDRMFrameDescriptor *d;
    int plane = 0;
    if (!m) return NULL;
    m->format = AV_PIX_FMT_DRM_PRIME;
    if (av_hwframe_map(m, frame, AV_HWFRAME_MAP_READ | AV_HWFRAME_MAP_DIRECT) < 0) goto fail;
    d = (const AVDRMFrameDescriptor *)m->data[0];
    for (int l = 0; l < d->nb_layers; l++) {
        for (int p = 0; p < d->layers[l].nb_planes; p++, plane++) {
            const AVDRMPlaneDescriptor *from = &d->layers[l].planes[p];
            if (plane >= 2 || d->objects[from->object_index].format_modifier != d->objects[0].format_modifier) goto fail;
            out->fd[plane] = d->objects[from->object_index].fd;
            out->offset[plane] = (uint32_t)from->offset;
            out->stride[plane] = (uint32_t)from->pitch;
        }
    }
    if (plane != 2) goto fail;
    out->modifier = d->objects[0].format_modifier;
    return m;
fail:
    av_frame_free(&m);
    return NULL;
}

/* Copies the picture to `out` as NV12: `w`*`h` luma bytes, then rows of
 * `(w+1)/2` chroma pairs. 0, or an error. */
int chr_va_read(const void *frame, uint8_t *out, uint32_t w, uint32_t h) {
    const AVFrame *from = frame;
    AVFrame *m = av_frame_alloc();
    int r;
    if (!m) return AVERROR(ENOMEM);
    m->format = AV_PIX_FMT_NV12;
    r = av_hwframe_transfer_data(m, from, 0);
    if (r >= 0 && (m->format != AV_PIX_FMT_NV12 || (uint32_t)m->width < w || (uint32_t)m->height < h)) r = AVERROR(EINVAL);
    if (r >= 0) {
        for (uint32_t y = 0; y < h; y++, out += w) memcpy(out, m->data[0] + (ptrdiff_t)y * m->linesize[0], w);
        w = (w + 1) / 2 * 2;
        for (uint32_t y = 0; y < (h + 1) / 2; y++, out += w) memcpy(out, m->data[1] + (ptrdiff_t)y * m->linesize[1], w);
    }
    av_frame_free(&m);
    return r;
}
