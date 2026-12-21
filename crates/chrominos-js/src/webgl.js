// WebGL 1 and 2 (FR-WEBGL-1, ADR-0056): WebGLRenderingContext and
// WebGL2RenderingContext over chrominos-webgl's GL state machine, which
// draws with wgpu. canvas.js loads this on the first WebGL getContext() or
// the first use of a WebGL interface. Each call reaches the context
// through the host operation gl(canvas, op, ...args); binary data crosses
// as Latin-1 strings, GL objects as ids.
(function (I) {
  'use strict';
  const { H, g, domError, nid, canvasSize, sourceOf, bytesToStr, strToBytes, addTimer, registerSurface } = I;
  // Chrome 159's constants, members (with their lengths) and extensions.
  const D = {"c1":{"DEPTH_BUFFER_BIT":256,"STENCIL_BUFFER_BIT":1024,"COLOR_BUFFER_BIT":16384,"POINTS":0,"LINES":1,"LINE_LOOP":2,"LINE_STRIP":3,"TRIANGLES":4,"TRIANGLE_STRIP":5,"TRIANGLE_FAN":6,"ZERO":0,"ONE":1,"SRC_COLOR":768,"ONE_MINUS_SRC_COLOR":769,"SRC_ALPHA":770,"ONE_MINUS_SRC_ALPHA":771,"DST_ALPHA":772,"ONE_MINUS_DST_ALPHA":773,"DST_COLOR":774,"ONE_MINUS_DST_COLOR":775,"SRC_ALPHA_SATURATE":776,"FUNC_ADD":32774,"BLEND_EQUATION":32777,"BLEND_EQUATION_RGB":32777,"BLEND_EQUATION_ALPHA":34877,"FUNC_SUBTRACT":32778,"FUNC_REVERSE_SUBTRACT":32779,"BLEND_DST_RGB":32968,"BLEND_SRC_RGB":32969,"BLEND_DST_ALPHA":32970,"BLEND_SRC_ALPHA":32971,"CONSTANT_COLOR":32769,"ONE_MINUS_CONSTANT_COLOR":32770,"CONSTANT_ALPHA":32771,"ONE_MINUS_CONSTANT_ALPHA":32772,"BLEND_COLOR":32773,"ARRAY_BUFFER":34962,"ELEMENT_ARRAY_BUFFER":34963,"ARRAY_BUFFER_BINDING":34964,"ELEMENT_ARRAY_BUFFER_BINDING":34965,"STREAM_DRAW":35040,"STATIC_DRAW":35044,"DYNAMIC_DRAW":35048,"BUFFER_SIZE":34660,"BUFFER_USAGE":34661,"CURRENT_VERTEX_ATTRIB":34342,"FRONT":1028,"BACK":1029,"FRONT_AND_BACK":1032,"TEXTURE_2D":3553,"CULL_FACE":2884,"BLEND":3042,"DITHER":3024,"STENCIL_TEST":2960,"DEPTH_TEST":2929,"SCISSOR_TEST":3089,"POLYGON_OFFSET_FILL":32823,"SAMPLE_ALPHA_TO_COVERAGE":32926,"SAMPLE_COVERAGE":32928,"NO_ERROR":0,"INVALID_ENUM":1280,"INVALID_VALUE":1281,"INVALID_OPERATION":1282,"OUT_OF_MEMORY":1285,"CW":2304,"CCW":2305,"LINE_WIDTH":2849,"ALIASED_POINT_SIZE_RANGE":33901,"ALIASED_LINE_WIDTH_RANGE":33902,"CULL_FACE_MODE":2885,"FRONT_FACE":2886,"DEPTH_RANGE":2928,"DEPTH_WRITEMASK":2930,"DEPTH_CLEAR_VALUE":2931,"DEPTH_FUNC":2932,"STENCIL_CLEAR_VALUE":2961,"STENCIL_FUNC":2962,"STENCIL_FAIL":2964,"STENCIL_PASS_DEPTH_FAIL":2965,"STENCIL_PASS_DEPTH_PASS":2966,"STENCIL_REF":2967,"STENCIL_VALUE_MASK":2963,"STENCIL_WRITEMASK":2968,"STENCIL_BACK_FUNC":34816,"STENCIL_BACK_FAIL":34817,"STENCIL_BACK_PASS_DEPTH_FAIL":34818,"STENCIL_BACK_PASS_DEPTH_PASS":34819,"STENCIL_BACK_REF":36003,"STENCIL_BACK_VALUE_MASK":36004,"STENCIL_BACK_WRITEMASK":36005,"VIEWPORT":2978,"SCISSOR_BOX":3088,"COLOR_CLEAR_VALUE":3106,"COLOR_WRITEMASK":3107,"UNPACK_ALIGNMENT":3317,"PACK_ALIGNMENT":3333,"MAX_TEXTURE_SIZE":3379,"MAX_VIEWPORT_DIMS":3386,"SUBPIXEL_BITS":3408,"RED_BITS":3410,"GREEN_BITS":3411,"BLUE_BITS":3412,"ALPHA_BITS":3413,"DEPTH_BITS":3414,"STENCIL_BITS":3415,"POLYGON_OFFSET_UNITS":10752,"POLYGON_OFFSET_FACTOR":32824,"TEXTURE_BINDING_2D":32873,"SAMPLE_BUFFERS":32936,"SAMPLES":32937,"SAMPLE_COVERAGE_VALUE":32938,"SAMPLE_COVERAGE_INVERT":32939,"COMPRESSED_TEXTURE_FORMATS":34467,"DONT_CARE":4352,"FASTEST":4353,"NICEST":4354,"GENERATE_MIPMAP_HINT":33170,"BYTE":5120,"UNSIGNED_BYTE":5121,"SHORT":5122,"UNSIGNED_SHORT":5123,"INT":5124,"UNSIGNED_INT":5125,"FLOAT":5126,"DEPTH_COMPONENT":6402,"ALPHA":6406,"RGB":6407,"RGBA":6408,"LUMINANCE":6409,"LUMINANCE_ALPHA":6410,"UNSIGNED_SHORT_4_4_4_4":32819,"UNSIGNED_SHORT_5_5_5_1":32820,"UNSIGNED_SHORT_5_6_5":33635,"FRAGMENT_SHADER":35632,"VERTEX_SHADER":35633,"MAX_VERTEX_ATTRIBS":34921,"MAX_VERTEX_UNIFORM_VECTORS":36347,"MAX_VARYING_VECTORS":36348,"MAX_COMBINED_TEXTURE_IMAGE_UNITS":35661,"MAX_VERTEX_TEXTURE_IMAGE_UNITS":35660,"MAX_TEXTURE_IMAGE_UNITS":34930,"MAX_FRAGMENT_UNIFORM_VECTORS":36349,"SHADER_TYPE":35663,"DELETE_STATUS":35712,"LINK_STATUS":35714,"VALIDATE_STATUS":35715,"ATTACHED_SHADERS":35717,"ACTIVE_UNIFORMS":35718,"ACTIVE_ATTRIBUTES":35721,"SHADING_LANGUAGE_VERSION":35724,"CURRENT_PROGRAM":35725,"NEVER":512,"LESS":513,"EQUAL":514,"LEQUAL":515,"GREATER":516,"NOTEQUAL":517,"GEQUAL":518,"ALWAYS":519,"KEEP":7680,"REPLACE":7681,"INCR":7682,"DECR":7683,"INVERT":5386,"INCR_WRAP":34055,"DECR_WRAP":34056,"VENDOR":7936,"RENDERER":7937,"VERSION":7938,"NEAREST":9728,"LINEAR":9729,"NEAREST_MIPMAP_NEAREST":9984,"LINEAR_MIPMAP_NEAREST":9985,"NEAREST_MIPMAP_LINEAR":9986,"LINEAR_MIPMAP_LINEAR":9987,"TEXTURE_MAG_FILTER":10240,"TEXTURE_MIN_FILTER":10241,"TEXTURE_WRAP_S":10242,"TEXTURE_WRAP_T":10243,"TEXTURE":5890,"TEXTURE_CUBE_MAP":34067,"TEXTURE_BINDING_CUBE_MAP":34068,"TEXTURE_CUBE_MAP_POSITIVE_X":34069,"TEXTURE_CUBE_MAP_NEGATIVE_X":34070,"TEXTURE_CUBE_MAP_POSITIVE_Y":34071,"TEXTURE_CUBE_MAP_NEGATIVE_Y":34072,"TEXTURE_CUBE_MAP_POSITIVE_Z":34073,"TEXTURE_CUBE_MAP_NEGATIVE_Z":34074,"MAX_CUBE_MAP_TEXTURE_SIZE":34076,"TEXTURE0":33984,"TEXTURE1":33985,"TEXTURE2":33986,"TEXTURE3":33987,"TEXTURE4":33988,"TEXTURE5":33989,"TEXTURE6":33990,"TEXTURE7":33991,"TEXTURE8":33992,"TEXTURE9":33993,"TEXTURE10":33994,"TEXTURE11":33995,"TEXTURE12":33996,"TEXTURE13":33997,"TEXTURE14":33998,"TEXTURE15":33999,"TEXTURE16":34000,"TEXTURE17":34001,"TEXTURE18":34002,"TEXTURE19":34003,"TEXTURE20":34004,"TEXTURE21":34005,"TEXTURE22":34006,"TEXTURE23":34007,"TEXTURE24":34008,"TEXTURE25":34009,"TEXTURE26":34010,"TEXTURE27":34011,"TEXTURE28":34012,"TEXTURE29":34013,"TEXTURE30":34014,"TEXTURE31":34015,"ACTIVE_TEXTURE":34016,"REPEAT":10497,"CLAMP_TO_EDGE":33071,"MIRRORED_REPEAT":33648,"FLOAT_VEC2":35664,"FLOAT_VEC3":35665,"FLOAT_VEC4":35666,"INT_VEC2":35667,"INT_VEC3":35668,"INT_VEC4":35669,"BOOL":35670,"BOOL_VEC2":35671,"BOOL_VEC3":35672,"BOOL_VEC4":35673,"FLOAT_MAT2":35674,"FLOAT_MAT3":35675,"FLOAT_MAT4":35676,"SAMPLER_2D":35678,"SAMPLER_CUBE":35680,"VERTEX_ATTRIB_ARRAY_ENABLED":34338,"VERTEX_ATTRIB_ARRAY_SIZE":34339,"VERTEX_ATTRIB_ARRAY_STRIDE":34340,"VERTEX_ATTRIB_ARRAY_TYPE":34341,"VERTEX_ATTRIB_ARRAY_NORMALIZED":34922,"VERTEX_ATTRIB_ARRAY_POINTER":34373,"VERTEX_ATTRIB_ARRAY_BUFFER_BINDING":34975,"IMPLEMENTATION_COLOR_READ_TYPE":35738,"IMPLEMENTATION_COLOR_READ_FORMAT":35739,"COMPILE_STATUS":35713,"LOW_FLOAT":36336,"MEDIUM_FLOAT":36337,"HIGH_FLOAT":36338,"LOW_INT":36339,"MEDIUM_INT":36340,"HIGH_INT":36341,"FRAMEBUFFER":36160,"RENDERBUFFER":36161,"RGBA4":32854,"RGB5_A1":32855,"RGB565":36194,"DEPTH_COMPONENT16":33189,"STENCIL_INDEX8":36168,"DEPTH_STENCIL":34041,"RENDERBUFFER_WIDTH":36162,"RENDERBUFFER_HEIGHT":36163,"RENDERBUFFER_INTERNAL_FORMAT":36164,"RENDERBUFFER_RED_SIZE":36176,"RENDERBUFFER_GREEN_SIZE":36177,"RENDERBUFFER_BLUE_SIZE":36178,"RENDERBUFFER_ALPHA_SIZE":36179,"RENDERBUFFER_DEPTH_SIZE":36180,"RENDERBUFFER_STENCIL_SIZE":36181,"FRAMEBUFFER_ATTACHMENT_OBJECT_TYPE":36048,"FRAMEBUFFER_ATTACHMENT_OBJECT_NAME":36049,"FRAMEBUFFER_ATTACHMENT_TEXTURE_LEVEL":36050,"FRAMEBUFFER_ATTACHMENT_TEXTURE_CUBE_MAP_FACE":36051,"COLOR_ATTACHMENT0":36064,"DEPTH_ATTACHMENT":36096,"STENCIL_ATTACHMENT":36128,"DEPTH_STENCIL_ATTACHMENT":33306,"NONE":0,"FRAMEBUFFER_COMPLETE":36053,"FRAMEBUFFER_INCOMPLETE_ATTACHMENT":36054,"FRAMEBUFFER_INCOMPLETE_MISSING_ATTACHMENT":36055,"FRAMEBUFFER_INCOMPLETE_DIMENSIONS":36057,"FRAMEBUFFER_UNSUPPORTED":36061,"FRAMEBUFFER_BINDING":36006,"RENDERBUFFER_BINDING":36007,"MAX_RENDERBUFFER_SIZE":34024,"INVALID_FRAMEBUFFER_OPERATION":1286,"UNPACK_FLIP_Y_WEBGL":37440,"UNPACK_PREMULTIPLY_ALPHA_WEBGL":37441,"CONTEXT_LOST_WEBGL":37442,"UNPACK_COLORSPACE_CONVERSION_WEBGL":37443,"BROWSER_DEFAULT_WEBGL":37444,"RGB8":32849,"RGBA8":32856},"c2":{"READ_BUFFER":3074,"UNPACK_ROW_LENGTH":3314,"UNPACK_SKIP_ROWS":3315,"UNPACK_SKIP_PIXELS":3316,"PACK_ROW_LENGTH":3330,"PACK_SKIP_ROWS":3331,"PACK_SKIP_PIXELS":3332,"COLOR":6144,"DEPTH":6145,"STENCIL":6146,"RED":6403,"RGB10_A2":32857,"TEXTURE_BINDING_3D":32874,"UNPACK_SKIP_IMAGES":32877,"UNPACK_IMAGE_HEIGHT":32878,"TEXTURE_3D":32879,"TEXTURE_WRAP_R":32882,"MAX_3D_TEXTURE_SIZE":32883,"UNSIGNED_INT_2_10_10_10_REV":33640,"MAX_ELEMENTS_VERTICES":33000,"MAX_ELEMENTS_INDICES":33001,"TEXTURE_MIN_LOD":33082,"TEXTURE_MAX_LOD":33083,"TEXTURE_BASE_LEVEL":33084,"TEXTURE_MAX_LEVEL":33085,"MIN":32775,"MAX":32776,"DEPTH_COMPONENT24":33190,"MAX_TEXTURE_LOD_BIAS":34045,"TEXTURE_COMPARE_MODE":34892,"TEXTURE_COMPARE_FUNC":34893,"CURRENT_QUERY":34917,"QUERY_RESULT":34918,"QUERY_RESULT_AVAILABLE":34919,"STREAM_READ":35041,"STREAM_COPY":35042,"STATIC_READ":35045,"STATIC_COPY":35046,"DYNAMIC_READ":35049,"DYNAMIC_COPY":35050,"MAX_DRAW_BUFFERS":34852,"DRAW_BUFFER0":34853,"DRAW_BUFFER1":34854,"DRAW_BUFFER2":34855,"DRAW_BUFFER3":34856,"DRAW_BUFFER4":34857,"DRAW_BUFFER5":34858,"DRAW_BUFFER6":34859,"DRAW_BUFFER7":34860,"DRAW_BUFFER8":34861,"DRAW_BUFFER9":34862,"DRAW_BUFFER10":34863,"DRAW_BUFFER11":34864,"DRAW_BUFFER12":34865,"DRAW_BUFFER13":34866,"DRAW_BUFFER14":34867,"DRAW_BUFFER15":34868,"MAX_FRAGMENT_UNIFORM_COMPONENTS":35657,"MAX_VERTEX_UNIFORM_COMPONENTS":35658,"SAMPLER_3D":35679,"SAMPLER_2D_SHADOW":35682,"FRAGMENT_SHADER_DERIVATIVE_HINT":35723,"PIXEL_PACK_BUFFER":35051,"PIXEL_UNPACK_BUFFER":35052,"PIXEL_PACK_BUFFER_BINDING":35053,"PIXEL_UNPACK_BUFFER_BINDING":35055,"SRGB":35904,"SRGB8":35905,"SRGB8_ALPHA8":35907,"COMPARE_REF_TO_TEXTURE":34894,"RGBA32F":34836,"RGB32F":34837,"RGBA16F":34842,"RGB16F":34843,"VERTEX_ATTRIB_ARRAY_INTEGER":35069,"MAX_ARRAY_TEXTURE_LAYERS":35071,"MIN_PROGRAM_TEXEL_OFFSET":35076,"MAX_PROGRAM_TEXEL_OFFSET":35077,"MAX_VARYING_COMPONENTS":35659,"TEXTURE_2D_ARRAY":35866,"TEXTURE_BINDING_2D_ARRAY":35869,"R11F_G11F_B10F":35898,"UNSIGNED_INT_10F_11F_11F_REV":35899,"RGB9_E5":35901,"UNSIGNED_INT_5_9_9_9_REV":35902,"TRANSFORM_FEEDBACK_BUFFER_MODE":35967,"MAX_TRANSFORM_FEEDBACK_SEPARATE_COMPONENTS":35968,"TRANSFORM_FEEDBACK_VARYINGS":35971,"TRANSFORM_FEEDBACK_BUFFER_START":35972,"TRANSFORM_FEEDBACK_BUFFER_SIZE":35973,"TRANSFORM_FEEDBACK_PRIMITIVES_WRITTEN":35976,"RASTERIZER_DISCARD":35977,"MAX_TRANSFORM_FEEDBACK_INTERLEAVED_COMPONENTS":35978,"MAX_TRANSFORM_FEEDBACK_SEPARATE_ATTRIBS":35979,"INTERLEAVED_ATTRIBS":35980,"SEPARATE_ATTRIBS":35981,"TRANSFORM_FEEDBACK_BUFFER":35982,"TRANSFORM_FEEDBACK_BUFFER_BINDING":35983,"RGBA32UI":36208,"RGB32UI":36209,"RGBA16UI":36214,"RGB16UI":36215,"RGBA8UI":36220,"RGB8UI":36221,"RGBA32I":36226,"RGB32I":36227,"RGBA16I":36232,"RGB16I":36233,"RGBA8I":36238,"RGB8I":36239,"RED_INTEGER":36244,"RGB_INTEGER":36248,"RGBA_INTEGER":36249,"SAMPLER_2D_ARRAY":36289,"SAMPLER_2D_ARRAY_SHADOW":36292,"SAMPLER_CUBE_SHADOW":36293,"UNSIGNED_INT_VEC2":36294,"UNSIGNED_INT_VEC3":36295,"UNSIGNED_INT_VEC4":36296,"INT_SAMPLER_2D":36298,"INT_SAMPLER_3D":36299,"INT_SAMPLER_CUBE":36300,"INT_SAMPLER_2D_ARRAY":36303,"UNSIGNED_INT_SAMPLER_2D":36306,"UNSIGNED_INT_SAMPLER_3D":36307,"UNSIGNED_INT_SAMPLER_CUBE":36308,"UNSIGNED_INT_SAMPLER_2D_ARRAY":36311,"DEPTH_COMPONENT32F":36012,"DEPTH32F_STENCIL8":36013,"FLOAT_32_UNSIGNED_INT_24_8_REV":36269,"FRAMEBUFFER_ATTACHMENT_COLOR_ENCODING":33296,"FRAMEBUFFER_ATTACHMENT_COMPONENT_TYPE":33297,"FRAMEBUFFER_ATTACHMENT_RED_SIZE":33298,"FRAMEBUFFER_ATTACHMENT_GREEN_SIZE":33299,"FRAMEBUFFER_ATTACHMENT_BLUE_SIZE":33300,"FRAMEBUFFER_ATTACHMENT_ALPHA_SIZE":33301,"FRAMEBUFFER_ATTACHMENT_DEPTH_SIZE":33302,"FRAMEBUFFER_ATTACHMENT_STENCIL_SIZE":33303,"FRAMEBUFFER_DEFAULT":33304,"UNSIGNED_INT_24_8":34042,"DEPTH24_STENCIL8":35056,"UNSIGNED_NORMALIZED":35863,"DRAW_FRAMEBUFFER_BINDING":36006,"READ_FRAMEBUFFER":36008,"DRAW_FRAMEBUFFER":36009,"READ_FRAMEBUFFER_BINDING":36010,"RENDERBUFFER_SAMPLES":36011,"FRAMEBUFFER_ATTACHMENT_TEXTURE_LAYER":36052,"MAX_COLOR_ATTACHMENTS":36063,"COLOR_ATTACHMENT1":36065,"COLOR_ATTACHMENT2":36066,"COLOR_ATTACHMENT3":36067,"COLOR_ATTACHMENT4":36068,"COLOR_ATTACHMENT5":36069,"COLOR_ATTACHMENT6":36070,"COLOR_ATTACHMENT7":36071,"COLOR_ATTACHMENT8":36072,"COLOR_ATTACHMENT9":36073,"COLOR_ATTACHMENT10":36074,"COLOR_ATTACHMENT11":36075,"COLOR_ATTACHMENT12":36076,"COLOR_ATTACHMENT13":36077,"COLOR_ATTACHMENT14":36078,"COLOR_ATTACHMENT15":36079,"FRAMEBUFFER_INCOMPLETE_MULTISAMPLE":36182,"MAX_SAMPLES":36183,"HALF_FLOAT":5131,"RG":33319,"RG_INTEGER":33320,"R8":33321,"RG8":33323,"R16F":33325,"R32F":33326,"RG16F":33327,"RG32F":33328,"R8I":33329,"R8UI":33330,"R16I":33331,"R16UI":33332,"R32I":33333,"R32UI":33334,"RG8I":33335,"RG8UI":33336,"RG16I":33337,"RG16UI":33338,"RG32I":33339,"RG32UI":33340,"VERTEX_ARRAY_BINDING":34229,"R8_SNORM":36756,"RG8_SNORM":36757,"RGB8_SNORM":36758,"RGBA8_SNORM":36759,"SIGNED_NORMALIZED":36764,"COPY_READ_BUFFER":36662,"COPY_WRITE_BUFFER":36663,"COPY_READ_BUFFER_BINDING":36662,"COPY_WRITE_BUFFER_BINDING":36663,"UNIFORM_BUFFER":35345,"UNIFORM_BUFFER_BINDING":35368,"UNIFORM_BUFFER_START":35369,"UNIFORM_BUFFER_SIZE":35370,"MAX_VERTEX_UNIFORM_BLOCKS":35371,"MAX_FRAGMENT_UNIFORM_BLOCKS":35373,"MAX_COMBINED_UNIFORM_BLOCKS":35374,"MAX_UNIFORM_BUFFER_BINDINGS":35375,"MAX_UNIFORM_BLOCK_SIZE":35376,"MAX_COMBINED_VERTEX_UNIFORM_COMPONENTS":35377,"MAX_COMBINED_FRAGMENT_UNIFORM_COMPONENTS":35379,"UNIFORM_BUFFER_OFFSET_ALIGNMENT":35380,"ACTIVE_UNIFORM_BLOCKS":35382,"UNIFORM_TYPE":35383,"UNIFORM_SIZE":35384,"UNIFORM_BLOCK_INDEX":35386,"UNIFORM_OFFSET":35387,"UNIFORM_ARRAY_STRIDE":35388,"UNIFORM_MATRIX_STRIDE":35389,"UNIFORM_IS_ROW_MAJOR":35390,"UNIFORM_BLOCK_BINDING":35391,"UNIFORM_BLOCK_DATA_SIZE":35392,"UNIFORM_BLOCK_ACTIVE_UNIFORMS":35394,"UNIFORM_BLOCK_ACTIVE_UNIFORM_INDICES":35395,"UNIFORM_BLOCK_REFERENCED_BY_VERTEX_SHADER":35396,"UNIFORM_BLOCK_REFERENCED_BY_FRAGMENT_SHADER":35398,"INVALID_INDEX":4294967295,"MAX_VERTEX_OUTPUT_COMPONENTS":37154,"MAX_FRAGMENT_INPUT_COMPONENTS":37157,"MAX_SERVER_WAIT_TIMEOUT":37137,"OBJECT_TYPE":37138,"SYNC_CONDITION":37139,"SYNC_STATUS":37140,"SYNC_FLAGS":37141,"SYNC_FENCE":37142,"SYNC_GPU_COMMANDS_COMPLETE":37143,"UNSIGNALED":37144,"SIGNALED":37145,"ALREADY_SIGNALED":37146,"TIMEOUT_EXPIRED":37147,"CONDITION_SATISFIED":37148,"WAIT_FAILED":37149,"SYNC_FLUSH_COMMANDS_BIT":1,"VERTEX_ATTRIB_ARRAY_DIVISOR":35070,"ANY_SAMPLES_PASSED":35887,"ANY_SAMPLES_PASSED_CONSERVATIVE":36202,"SAMPLER_BINDING":35097,"RGB10_A2UI":36975,"INT_2_10_10_10_REV":36255,"TRANSFORM_FEEDBACK":36386,"TRANSFORM_FEEDBACK_PAUSED":36387,"TRANSFORM_FEEDBACK_ACTIVE":36388,"TRANSFORM_FEEDBACK_BINDING":36389,"TEXTURE_IMMUTABLE_FORMAT":37167,"MAX_ELEMENT_INDEX":36203,"TEXTURE_IMMUTABLE_LEVELS":33503,"TIMEOUT_IGNORED":-1,"MAX_CLIENT_WAIT_TIMEOUT_WEBGL":37447,"FLOAT_MAT2x3":35685,"FLOAT_MAT2x4":35686,"FLOAT_MAT3x2":35687,"FLOAT_MAT3x4":35688,"FLOAT_MAT4x2":35689,"FLOAT_MAT4x3":35690},"m1":[["activeTexture","f1"],["attachShader","f2"],["bindAttribLocation","f3"],["bindBuffer","f2"],["bindFramebuffer","f2"],["bindRenderbuffer","f2"],["bindTexture","f2"],["blendColor","f4"],["blendEquation","f1"],["blendEquationSeparate","f2"],["blendFunc","f2"],["blendFuncSeparate","f4"],["bufferData","f3"],["bufferSubData","f3"],["canvas","get"],["checkFramebufferStatus","f1"],["clear","f1"],["clearColor","f4"],["clearDepth","f1"],["clearStencil","f1"],["colorMask","f4"],["compileShader","f1"],["compressedTexImage2D","f7"],["compressedTexSubImage2D","f8"],["constructor","f0"],["copyTexImage2D","f8"],["copyTexSubImage2D","f8"],["createBuffer","f0"],["createFramebuffer","f0"],["createProgram","f0"],["createRenderbuffer","f0"],["createShader","f1"],["createTexture","f0"],["cullFace","f1"],["deleteBuffer","f1"],["deleteFramebuffer","f1"],["deleteProgram","f1"],["deleteRenderbuffer","f1"],["deleteShader","f1"],["deleteTexture","f1"],["depthFunc","f1"],["depthMask","f1"],["depthRange","f2"],["detachShader","f2"],["disable","f1"],["disableVertexAttribArray","f1"],["drawArrays","f3"],["drawElements","f4"],["drawingBufferColorSpace","getset"],["drawingBufferFormat","get"],["drawingBufferHeight","get"],["drawingBufferStorage","f3"],["drawingBufferWidth","get"],["enable","f1"],["enableVertexAttribArray","f1"],["finish","f0"],["flush","f0"],["framebufferRenderbuffer","f4"],["framebufferTexture2D","f5"],["frontFace","f1"],["generateMipmap","f1"],["getActiveAttrib","f2"],["getActiveUniform","f2"],["getAttachedShaders","f1"],["getAttribLocation","f2"],["getBufferParameter","f2"],["getContextAttributes","f0"],["getError","f0"],["getExtension","f1"],["getFramebufferAttachmentParameter","f3"],["getParameter","f1"],["getProgramInfoLog","f1"],["getProgramParameter","f2"],["getRenderbufferParameter","f2"],["getShaderInfoLog","f1"],["getShaderParameter","f2"],["getShaderPrecisionFormat","f2"],["getShaderSource","f1"],["getSupportedExtensions","f0"],["getTexParameter","f2"],["getUniform","f2"],["getUniformLocation","f2"],["getVertexAttrib","f2"],["getVertexAttribOffset","f2"],["hint","f2"],["isBuffer","f1"],["isContextLost","f0"],["isEnabled","f1"],["isFramebuffer","f1"],["isProgram","f1"],["isRenderbuffer","f1"],["isShader","f1"],["isTexture","f1"],["lineWidth","f1"],["linkProgram","f1"],["makeXRCompatible","f0"],["pixelStorei","f2"],["polygonOffset","f2"],["readPixels","f7"],["renderbufferStorage","f4"],["sampleCoverage","f2"],["scissor","f4"],["shaderSource","f2"],["stencilFunc","f3"],["stencilFuncSeparate","f4"],["stencilMask","f1"],["stencilMaskSeparate","f2"],["stencilOp","f3"],["stencilOpSeparate","f4"],["texElementSubImage2D","f5"],["texImage2D","f6"],["texParameterf","f3"],["texParameteri","f3"],["texSubImage2D","f7"],["uniform1f","f2"],["uniform1fv","f2"],["uniform1i","f2"],["uniform1iv","f2"],["uniform2f","f3"],["uniform2fv","f2"],["uniform2i","f3"],["uniform2iv","f2"],["uniform3f","f4"],["uniform3fv","f2"],["uniform3i","f4"],["uniform3iv","f2"],["uniform4f","f5"],["uniform4fv","f2"],["uniform4i","f5"],["uniform4iv","f2"],["uniformMatrix2fv","f3"],["uniformMatrix3fv","f3"],["uniformMatrix4fv","f3"],["unpackColorSpace","getset"],["useProgram","f1"],["validateProgram","f1"],["vertexAttrib1f","f2"],["vertexAttrib1fv","f2"],["vertexAttrib2f","f3"],["vertexAttrib2fv","f2"],["vertexAttrib3f","f4"],["vertexAttrib3fv","f2"],["vertexAttrib4f","f5"],["vertexAttrib4fv","f2"],["vertexAttribPointer","f6"],["viewport","f4"]],"m2":[["activeTexture","f1"],["attachShader","f2"],["beginQuery","f2"],["beginTransformFeedback","f1"],["bindAttribLocation","f3"],["bindBuffer","f2"],["bindBufferBase","f3"],["bindBufferRange","f5"],["bindFramebuffer","f2"],["bindRenderbuffer","f2"],["bindSampler","f2"],["bindTexture","f2"],["bindTransformFeedback","f2"],["bindVertexArray","f1"],["blendColor","f4"],["blendEquation","f1"],["blendEquationSeparate","f2"],["blendFunc","f2"],["blendFuncSeparate","f4"],["blitFramebuffer","f10"],["bufferData","f3"],["bufferSubData","f3"],["canvas","get"],["checkFramebufferStatus","f1"],["clear","f1"],["clearBufferfi","f4"],["clearBufferfv","f3"],["clearBufferiv","f3"],["clearBufferuiv","f3"],["clearColor","f4"],["clearDepth","f1"],["clearStencil","f1"],["clientWaitSync","f3"],["colorMask","f4"],["compileShader","f1"],["compressedTexImage2D","f7"],["compressedTexImage3D","f8"],["compressedTexSubImage2D","f8"],["compressedTexSubImage3D","f10"],["constructor","f0"],["copyBufferSubData","f5"],["copyTexImage2D","f8"],["copyTexSubImage2D","f8"],["copyTexSubImage3D","f9"],["createBuffer","f0"],["createFramebuffer","f0"],["createProgram","f0"],["createQuery","f0"],["createRenderbuffer","f0"],["createSampler","f0"],["createShader","f1"],["createTexture","f0"],["createTransformFeedback","f0"],["createVertexArray","f0"],["cullFace","f1"],["deleteBuffer","f1"],["deleteFramebuffer","f1"],["deleteProgram","f1"],["deleteQuery","f1"],["deleteRenderbuffer","f1"],["deleteSampler","f1"],["deleteShader","f1"],["deleteSync","f1"],["deleteTexture","f1"],["deleteTransformFeedback","f1"],["deleteVertexArray","f1"],["depthFunc","f1"],["depthMask","f1"],["depthRange","f2"],["detachShader","f2"],["disable","f1"],["disableVertexAttribArray","f1"],["drawArrays","f3"],["drawArraysInstanced","f4"],["drawBuffers","f1"],["drawElements","f4"],["drawElementsInstanced","f5"],["drawRangeElements","f6"],["drawingBufferColorSpace","getset"],["drawingBufferFormat","get"],["drawingBufferHeight","get"],["drawingBufferStorage","f3"],["drawingBufferWidth","get"],["enable","f1"],["enableVertexAttribArray","f1"],["endQuery","f1"],["endTransformFeedback","f0"],["fenceSync","f2"],["finish","f0"],["flush","f0"],["framebufferRenderbuffer","f4"],["framebufferTexture2D","f5"],["framebufferTextureLayer","f5"],["frontFace","f1"],["generateMipmap","f1"],["getActiveAttrib","f2"],["getActiveUniform","f2"],["getActiveUniformBlockName","f2"],["getActiveUniformBlockParameter","f3"],["getActiveUniforms","f3"],["getAttachedShaders","f1"],["getAttribLocation","f2"],["getBufferParameter","f2"],["getBufferSubData","f3"],["getContextAttributes","f0"],["getError","f0"],["getExtension","f1"],["getFragDataLocation","f2"],["getFramebufferAttachmentParameter","f3"],["getIndexedParameter","f2"],["getInternalformatParameter","f3"],["getParameter","f1"],["getProgramInfoLog","f1"],["getProgramParameter","f2"],["getQuery","f2"],["getQueryParameter","f2"],["getRenderbufferParameter","f2"],["getSamplerParameter","f2"],["getShaderInfoLog","f1"],["getShaderParameter","f2"],["getShaderPrecisionFormat","f2"],["getShaderSource","f1"],["getSupportedExtensions","f0"],["getSyncParameter","f2"],["getTexParameter","f2"],["getTransformFeedbackVarying","f2"],["getUniform","f2"],["getUniformBlockIndex","f2"],["getUniformIndices","f2"],["getUniformLocation","f2"],["getVertexAttrib","f2"],["getVertexAttribOffset","f2"],["hint","f2"],["invalidateFramebuffer","f2"],["invalidateSubFramebuffer","f6"],["isBuffer","f1"],["isContextLost","f0"],["isEnabled","f1"],["isFramebuffer","f1"],["isProgram","f1"],["isQuery","f1"],["isRenderbuffer","f1"],["isSampler","f1"],["isShader","f1"],["isSync","f1"],["isTexture","f1"],["isTransformFeedback","f1"],["isVertexArray","f1"],["lineWidth","f1"],["linkProgram","f1"],["makeXRCompatible","f0"],["pauseTransformFeedback","f0"],["pixelStorei","f2"],["polygonOffset","f2"],["readBuffer","f1"],["readPixels","f7"],["renderbufferStorage","f4"],["renderbufferStorageMultisample","f5"],["resumeTransformFeedback","f0"],["sampleCoverage","f2"],["samplerParameterf","f3"],["samplerParameteri","f3"],["scissor","f4"],["shaderSource","f2"],["stencilFunc","f3"],["stencilFuncSeparate","f4"],["stencilMask","f1"],["stencilMaskSeparate","f2"],["stencilOp","f3"],["stencilOpSeparate","f4"],["texElementSubImage2D","f5"],["texImage2D","f6"],["texImage3D","f10"],["texParameterf","f3"],["texParameteri","f3"],["texStorage2D","f5"],["texStorage3D","f6"],["texSubImage2D","f7"],["texSubImage3D","f11"],["transformFeedbackVaryings","f3"],["uniform1f","f2"],["uniform1fv","f2"],["uniform1i","f2"],["uniform1iv","f2"],["uniform1ui","f2"],["uniform1uiv","f2"],["uniform2f","f3"],["uniform2fv","f2"],["uniform2i","f3"],["uniform2iv","f2"],["uniform2ui","f3"],["uniform2uiv","f2"],["uniform3f","f4"],["uniform3fv","f2"],["uniform3i","f4"],["uniform3iv","f2"],["uniform3ui","f4"],["uniform3uiv","f2"],["uniform4f","f5"],["uniform4fv","f2"],["uniform4i","f5"],["uniform4iv","f2"],["uniform4ui","f5"],["uniform4uiv","f2"],["uniformBlockBinding","f3"],["uniformMatrix2fv","f3"],["uniformMatrix2x3fv","f3"],["uniformMatrix2x4fv","f3"],["uniformMatrix3fv","f3"],["uniformMatrix3x2fv","f3"],["uniformMatrix3x4fv","f3"],["uniformMatrix4fv","f3"],["uniformMatrix4x2fv","f3"],["uniformMatrix4x3fv","f3"],["unpackColorSpace","getset"],["useProgram","f1"],["validateProgram","f1"],["vertexAttrib1f","f2"],["vertexAttrib1fv","f2"],["vertexAttrib2f","f3"],["vertexAttrib2fv","f2"],["vertexAttrib3f","f4"],["vertexAttrib3fv","f2"],["vertexAttrib4f","f5"],["vertexAttrib4fv","f2"],["vertexAttribDivisor","f2"],["vertexAttribI4i","f5"],["vertexAttribI4iv","f2"],["vertexAttribI4ui","f5"],["vertexAttribI4uiv","f2"],["vertexAttribIPointer","f5"],["vertexAttribPointer","f6"],["viewport","f4"],["waitSync","f3"]],"ext":{"webgl:ANGLE_instanced_arrays":{"tag":"[object ANGLEInstancedArrays]","consts":{"VERTEX_ATTRIB_ARRAY_DIVISOR_ANGLE":35070},"members":[["drawArraysInstancedANGLE","f4"],["drawElementsInstancedANGLE","f5"],["vertexAttribDivisorANGLE","f2"]]},"webgl:EXT_blend_minmax":{"tag":"[object EXTBlendMinMax]","consts":{"MIN_EXT":32775,"MAX_EXT":32776},"members":[]},"webgl:EXT_color_buffer_half_float":{"tag":"[object EXTColorBufferHalfFloat]","consts":{"RGBA16F_EXT":34842,"RGB16F_EXT":34843,"FRAMEBUFFER_ATTACHMENT_COMPONENT_TYPE_EXT":33297,"UNSIGNED_NORMALIZED_EXT":35863},"members":[]},"webgl:EXT_float_blend":{"tag":"[object EXTFloatBlend]","consts":{},"members":[]},"webgl:EXT_frag_depth":{"tag":"[object EXTFragDepth]","consts":{},"members":[]},"webgl:EXT_shader_texture_lod":{"tag":"[object EXTShaderTextureLOD]","consts":{},"members":[]},"webgl:EXT_texture_filter_anisotropic":{"tag":"[object EXTTextureFilterAnisotropic]","consts":{"TEXTURE_MAX_ANISOTROPY_EXT":34046,"MAX_TEXTURE_MAX_ANISOTROPY_EXT":34047},"members":[]},"webgl:EXT_sRGB":{"tag":"[object EXTsRGB]","consts":{"SRGB_EXT":35904,"SRGB_ALPHA_EXT":35906,"SRGB8_ALPHA8_EXT":35907,"FRAMEBUFFER_ATTACHMENT_COLOR_ENCODING_EXT":33296},"members":[]},"webgl:KHR_parallel_shader_compile":{"tag":"[object KHRParallelShaderCompile]","consts":{"COMPLETION_STATUS_KHR":37297},"members":[]},"webgl:OES_element_index_uint":{"tag":"[object OESElementIndexUint]","consts":{},"members":[]},"webgl:OES_fbo_render_mipmap":{"tag":"[object OESFboRenderMipmap]","consts":{},"members":[]},"webgl:OES_standard_derivatives":{"tag":"[object OESStandardDerivatives]","consts":{"FRAGMENT_SHADER_DERIVATIVE_HINT_OES":35723},"members":[]},"webgl:OES_texture_float":{"tag":"[object OESTextureFloat]","consts":{},"members":[]},"webgl:OES_texture_float_linear":{"tag":"[object OESTextureFloatLinear]","consts":{},"members":[]},"webgl:OES_texture_half_float":{"tag":"[object OESTextureHalfFloat]","consts":{"HALF_FLOAT_OES":36193},"members":[]},"webgl:OES_texture_half_float_linear":{"tag":"[object OESTextureHalfFloatLinear]","consts":{},"members":[]},"webgl:OES_vertex_array_object":{"tag":"[object OESVertexArrayObject]","consts":{"VERTEX_ARRAY_BINDING_OES":34229},"members":[["bindVertexArrayOES","f0"],["createVertexArrayOES","f0"],["deleteVertexArrayOES","f0"],["isVertexArrayOES","f0"]]},"webgl:WEBGL_color_buffer_float":{"tag":"[object WebGLColorBufferFloat]","consts":{"RGBA32F_EXT":34836,"FRAMEBUFFER_ATTACHMENT_COMPONENT_TYPE_EXT":33297,"UNSIGNED_NORMALIZED_EXT":35863},"members":[]},"webgl:WEBGL_debug_renderer_info":{"tag":"[object WebGLDebugRendererInfo]","consts":{"UNMASKED_VENDOR_WEBGL":37445,"UNMASKED_RENDERER_WEBGL":37446},"members":[]},"webgl:WEBGL_depth_texture":{"tag":"[object WebGLDepthTexture]","consts":{"UNSIGNED_INT_24_8_WEBGL":34042},"members":[]},"webgl:WEBGL_draw_buffers":{"tag":"[object WebGLDrawBuffers]","consts":{"COLOR_ATTACHMENT0_WEBGL":36064,"COLOR_ATTACHMENT1_WEBGL":36065,"COLOR_ATTACHMENT2_WEBGL":36066,"COLOR_ATTACHMENT3_WEBGL":36067,"COLOR_ATTACHMENT4_WEBGL":36068,"COLOR_ATTACHMENT5_WEBGL":36069,"COLOR_ATTACHMENT6_WEBGL":36070,"COLOR_ATTACHMENT7_WEBGL":36071,"COLOR_ATTACHMENT8_WEBGL":36072,"COLOR_ATTACHMENT9_WEBGL":36073,"COLOR_ATTACHMENT10_WEBGL":36074,"COLOR_ATTACHMENT11_WEBGL":36075,"COLOR_ATTACHMENT12_WEBGL":36076,"COLOR_ATTACHMENT13_WEBGL":36077,"COLOR_ATTACHMENT14_WEBGL":36078,"COLOR_ATTACHMENT15_WEBGL":36079,"DRAW_BUFFER0_WEBGL":34853,"DRAW_BUFFER1_WEBGL":34854,"DRAW_BUFFER2_WEBGL":34855,"DRAW_BUFFER3_WEBGL":34856,"DRAW_BUFFER4_WEBGL":34857,"DRAW_BUFFER5_WEBGL":34858,"DRAW_BUFFER6_WEBGL":34859,"DRAW_BUFFER7_WEBGL":34860,"DRAW_BUFFER8_WEBGL":34861,"DRAW_BUFFER9_WEBGL":34862,"DRAW_BUFFER10_WEBGL":34863,"DRAW_BUFFER11_WEBGL":34864,"DRAW_BUFFER12_WEBGL":34865,"DRAW_BUFFER13_WEBGL":34866,"DRAW_BUFFER14_WEBGL":34867,"DRAW_BUFFER15_WEBGL":34868,"MAX_COLOR_ATTACHMENTS_WEBGL":36063,"MAX_DRAW_BUFFERS_WEBGL":34852},"members":[["drawBuffersWEBGL","f1"]]},"webgl:WEBGL_lose_context":{"tag":"[object WebGLLoseContext]","consts":{},"members":[["loseContext","f0"],["restoreContext","f0"]]},"webgl2:EXT_color_buffer_float":{"tag":"[object EXTColorBufferFloat]","consts":{},"members":[]},"webgl2:EXT_color_buffer_half_float":{"tag":"[object EXTColorBufferHalfFloat]","consts":{"RGBA16F_EXT":34842,"RGB16F_EXT":34843,"FRAMEBUFFER_ATTACHMENT_COMPONENT_TYPE_EXT":33297,"UNSIGNED_NORMALIZED_EXT":35863},"members":[]},"webgl2:EXT_float_blend":{"tag":"[object EXTFloatBlend]","consts":{},"members":[]},"webgl2:EXT_texture_filter_anisotropic":{"tag":"[object EXTTextureFilterAnisotropic]","consts":{"TEXTURE_MAX_ANISOTROPY_EXT":34046,"MAX_TEXTURE_MAX_ANISOTROPY_EXT":34047},"members":[]},"webgl2:KHR_parallel_shader_compile":{"tag":"[object KHRParallelShaderCompile]","consts":{"COMPLETION_STATUS_KHR":37297},"members":[]},"webgl2:OES_texture_float_linear":{"tag":"[object OESTextureFloatLinear]","consts":{},"members":[]},"webgl2:WEBGL_debug_renderer_info":{"tag":"[object WebGLDebugRendererInfo]","consts":{"UNMASKED_VENDOR_WEBGL":37445,"UNMASKED_RENDERER_WEBGL":37446},"members":[]},"webgl2:WEBGL_lose_context":{"tag":"[object WebGLLoseContext]","consts":{},"members":[["loseContext","f0"],["restoreContext","f0"]]}},"ext1":["ANGLE_instanced_arrays","EXT_blend_minmax","EXT_color_buffer_half_float","EXT_float_blend","EXT_frag_depth","EXT_shader_texture_lod","EXT_texture_filter_anisotropic","EXT_sRGB","KHR_parallel_shader_compile","OES_element_index_uint","OES_fbo_render_mipmap","OES_standard_derivatives","OES_texture_float","OES_texture_float_linear","OES_texture_half_float","OES_texture_half_float_linear","OES_vertex_array_object","WEBGL_color_buffer_float","WEBGL_debug_renderer_info","WEBGL_depth_texture","WEBGL_draw_buffers","WEBGL_lose_context"],"ext2":["EXT_color_buffer_float","EXT_color_buffer_half_float","EXT_float_blend","EXT_texture_filter_anisotropic","KHR_parallel_shader_compile","OES_texture_float_linear","WEBGL_debug_renderer_info","WEBGL_lose_context"],"keys1":["canvas","drawingBufferWidth","drawingBufferHeight","drawingBufferColorSpace","unpackColorSpace","DEPTH_BUFFER_BIT","STENCIL_BUFFER_BIT","COLOR_BUFFER_BIT","POINTS","LINES","LINE_LOOP","LINE_STRIP","TRIANGLES","TRIANGLE_STRIP","TRIANGLE_FAN","ZERO","ONE","SRC_COLOR","ONE_MINUS_SRC_COLOR","SRC_ALPHA","ONE_MINUS_SRC_ALPHA","DST_ALPHA","ONE_MINUS_DST_ALPHA","DST_COLOR","ONE_MINUS_DST_COLOR","SRC_ALPHA_SATURATE","FUNC_ADD","BLEND_EQUATION","BLEND_EQUATION_RGB","BLEND_EQUATION_ALPHA","FUNC_SUBTRACT","FUNC_REVERSE_SUBTRACT","BLEND_DST_RGB","BLEND_SRC_RGB","BLEND_DST_ALPHA","BLEND_SRC_ALPHA","CONSTANT_COLOR","ONE_MINUS_CONSTANT_COLOR","CONSTANT_ALPHA","ONE_MINUS_CONSTANT_ALPHA","BLEND_COLOR","ARRAY_BUFFER","ELEMENT_ARRAY_BUFFER","ARRAY_BUFFER_BINDING","ELEMENT_ARRAY_BUFFER_BINDING","STREAM_DRAW","STATIC_DRAW","DYNAMIC_DRAW","BUFFER_SIZE","BUFFER_USAGE","CURRENT_VERTEX_ATTRIB","FRONT","BACK","FRONT_AND_BACK","TEXTURE_2D","CULL_FACE","BLEND","DITHER","STENCIL_TEST","DEPTH_TEST","SCISSOR_TEST","POLYGON_OFFSET_FILL","SAMPLE_ALPHA_TO_COVERAGE","SAMPLE_COVERAGE","NO_ERROR","INVALID_ENUM","INVALID_VALUE","INVALID_OPERATION","OUT_OF_MEMORY","CW","CCW","LINE_WIDTH","ALIASED_POINT_SIZE_RANGE","ALIASED_LINE_WIDTH_RANGE","CULL_FACE_MODE","FRONT_FACE","DEPTH_RANGE","DEPTH_WRITEMASK","DEPTH_CLEAR_VALUE","DEPTH_FUNC","STENCIL_CLEAR_VALUE","STENCIL_FUNC","STENCIL_FAIL","STENCIL_PASS_DEPTH_FAIL","STENCIL_PASS_DEPTH_PASS","STENCIL_REF","STENCIL_VALUE_MASK","STENCIL_WRITEMASK","STENCIL_BACK_FUNC","STENCIL_BACK_FAIL","STENCIL_BACK_PASS_DEPTH_FAIL","STENCIL_BACK_PASS_DEPTH_PASS","STENCIL_BACK_REF","STENCIL_BACK_VALUE_MASK","STENCIL_BACK_WRITEMASK","VIEWPORT","SCISSOR_BOX","COLOR_CLEAR_VALUE","COLOR_WRITEMASK","UNPACK_ALIGNMENT","PACK_ALIGNMENT","MAX_TEXTURE_SIZE","MAX_VIEWPORT_DIMS","SUBPIXEL_BITS","RED_BITS","GREEN_BITS","BLUE_BITS","ALPHA_BITS","DEPTH_BITS","STENCIL_BITS","POLYGON_OFFSET_UNITS","POLYGON_OFFSET_FACTOR","TEXTURE_BINDING_2D","SAMPLE_BUFFERS","SAMPLES","SAMPLE_COVERAGE_VALUE","SAMPLE_COVERAGE_INVERT","COMPRESSED_TEXTURE_FORMATS","DONT_CARE","FASTEST","NICEST","GENERATE_MIPMAP_HINT","BYTE","UNSIGNED_BYTE","SHORT","UNSIGNED_SHORT","INT","UNSIGNED_INT","FLOAT","DEPTH_COMPONENT","ALPHA","RGB","RGBA","LUMINANCE","LUMINANCE_ALPHA","UNSIGNED_SHORT_4_4_4_4","UNSIGNED_SHORT_5_5_5_1","UNSIGNED_SHORT_5_6_5","FRAGMENT_SHADER","VERTEX_SHADER","MAX_VERTEX_ATTRIBS","MAX_VERTEX_UNIFORM_VECTORS","MAX_VARYING_VECTORS","MAX_COMBINED_TEXTURE_IMAGE_UNITS","MAX_VERTEX_TEXTURE_IMAGE_UNITS","MAX_TEXTURE_IMAGE_UNITS","MAX_FRAGMENT_UNIFORM_VECTORS","SHADER_TYPE","DELETE_STATUS","LINK_STATUS","VALIDATE_STATUS","ATTACHED_SHADERS","ACTIVE_UNIFORMS","ACTIVE_ATTRIBUTES","SHADING_LANGUAGE_VERSION","CURRENT_PROGRAM","NEVER","LESS","EQUAL","LEQUAL","GREATER","NOTEQUAL","GEQUAL","ALWAYS","KEEP","REPLACE","INCR","DECR","INVERT","INCR_WRAP","DECR_WRAP","VENDOR","RENDERER","VERSION","NEAREST","LINEAR","NEAREST_MIPMAP_NEAREST","LINEAR_MIPMAP_NEAREST","NEAREST_MIPMAP_LINEAR","LINEAR_MIPMAP_LINEAR","TEXTURE_MAG_FILTER","TEXTURE_MIN_FILTER","TEXTURE_WRAP_S","TEXTURE_WRAP_T","TEXTURE","TEXTURE_CUBE_MAP","TEXTURE_BINDING_CUBE_MAP","TEXTURE_CUBE_MAP_POSITIVE_X","TEXTURE_CUBE_MAP_NEGATIVE_X","TEXTURE_CUBE_MAP_POSITIVE_Y","TEXTURE_CUBE_MAP_NEGATIVE_Y","TEXTURE_CUBE_MAP_POSITIVE_Z","TEXTURE_CUBE_MAP_NEGATIVE_Z","MAX_CUBE_MAP_TEXTURE_SIZE","TEXTURE0","TEXTURE1","TEXTURE2","TEXTURE3","TEXTURE4","TEXTURE5","TEXTURE6","TEXTURE7","TEXTURE8","TEXTURE9","TEXTURE10","TEXTURE11","TEXTURE12","TEXTURE13","TEXTURE14","TEXTURE15","TEXTURE16","TEXTURE17","TEXTURE18","TEXTURE19","TEXTURE20","TEXTURE21","TEXTURE22","TEXTURE23","TEXTURE24","TEXTURE25","TEXTURE26","TEXTURE27","TEXTURE28","TEXTURE29","TEXTURE30","TEXTURE31","ACTIVE_TEXTURE","REPEAT","CLAMP_TO_EDGE","MIRRORED_REPEAT","FLOAT_VEC2","FLOAT_VEC3","FLOAT_VEC4","INT_VEC2","INT_VEC3","INT_VEC4","BOOL","BOOL_VEC2","BOOL_VEC3","BOOL_VEC4","FLOAT_MAT2","FLOAT_MAT3","FLOAT_MAT4","SAMPLER_2D","SAMPLER_CUBE","VERTEX_ATTRIB_ARRAY_ENABLED","VERTEX_ATTRIB_ARRAY_SIZE","VERTEX_ATTRIB_ARRAY_STRIDE","VERTEX_ATTRIB_ARRAY_TYPE","VERTEX_ATTRIB_ARRAY_NORMALIZED","VERTEX_ATTRIB_ARRAY_POINTER","VERTEX_ATTRIB_ARRAY_BUFFER_BINDING","IMPLEMENTATION_COLOR_READ_TYPE","IMPLEMENTATION_COLOR_READ_FORMAT","COMPILE_STATUS","LOW_FLOAT","MEDIUM_FLOAT","HIGH_FLOAT","LOW_INT","MEDIUM_INT","HIGH_INT","FRAMEBUFFER","RENDERBUFFER","RGBA4","RGB5_A1","RGB565","DEPTH_COMPONENT16","STENCIL_INDEX8","DEPTH_STENCIL","RENDERBUFFER_WIDTH","RENDERBUFFER_HEIGHT","RENDERBUFFER_INTERNAL_FORMAT","RENDERBUFFER_RED_SIZE","RENDERBUFFER_GREEN_SIZE","RENDERBUFFER_BLUE_SIZE","RENDERBUFFER_ALPHA_SIZE","RENDERBUFFER_DEPTH_SIZE","RENDERBUFFER_STENCIL_SIZE","FRAMEBUFFER_ATTACHMENT_OBJECT_TYPE","FRAMEBUFFER_ATTACHMENT_OBJECT_NAME","FRAMEBUFFER_ATTACHMENT_TEXTURE_LEVEL","FRAMEBUFFER_ATTACHMENT_TEXTURE_CUBE_MAP_FACE","COLOR_ATTACHMENT0","DEPTH_ATTACHMENT","STENCIL_ATTACHMENT","DEPTH_STENCIL_ATTACHMENT","NONE","FRAMEBUFFER_COMPLETE","FRAMEBUFFER_INCOMPLETE_ATTACHMENT","FRAMEBUFFER_INCOMPLETE_MISSING_ATTACHMENT","FRAMEBUFFER_INCOMPLETE_DIMENSIONS","FRAMEBUFFER_UNSUPPORTED","FRAMEBUFFER_BINDING","RENDERBUFFER_BINDING","MAX_RENDERBUFFER_SIZE","INVALID_FRAMEBUFFER_OPERATION","UNPACK_FLIP_Y_WEBGL","UNPACK_PREMULTIPLY_ALPHA_WEBGL","CONTEXT_LOST_WEBGL","UNPACK_COLORSPACE_CONVERSION_WEBGL","BROWSER_DEFAULT_WEBGL","activeTexture","attachShader","bindAttribLocation","bindRenderbuffer","blendColor","blendEquation","blendEquationSeparate","blendFunc","blendFuncSeparate","bufferData","bufferSubData","checkFramebufferStatus","compileShader","compressedTexImage2D","compressedTexSubImage2D","copyTexImage2D","copyTexSubImage2D","createBuffer","createFramebuffer","createProgram","createRenderbuffer","createShader","createTexture","cullFace","deleteBuffer","deleteFramebuffer","deleteProgram","deleteRenderbuffer","deleteShader","deleteTexture","depthFunc","depthMask","depthRange","detachShader","disable","enable","finish","flush","framebufferRenderbuffer","framebufferTexture2D","frontFace","generateMipmap","getActiveAttrib","getActiveUniform","getAttachedShaders","getAttribLocation","getBufferParameter","getContextAttributes","getError","getExtension","getFramebufferAttachmentParameter","getParameter","getProgramInfoLog","getProgramParameter","getRenderbufferParameter","getShaderInfoLog","getShaderParameter","getShaderPrecisionFormat","getShaderSource","getSupportedExtensions","getTexParameter","getUniform","getUniformLocation","getVertexAttrib","getVertexAttribOffset","hint","isBuffer","isContextLost","isEnabled","isFramebuffer","isProgram","isRenderbuffer","isShader","isTexture","lineWidth","linkProgram","pixelStorei","polygonOffset","readPixels","renderbufferStorage","sampleCoverage","shaderSource","stencilFunc","stencilFuncSeparate","stencilMask","stencilMaskSeparate","stencilOp","stencilOpSeparate","texImage2D","texParameterf","texParameteri","texSubImage2D","useProgram","validateProgram","bindBuffer","bindFramebuffer","bindTexture","clear","clearColor","clearDepth","clearStencil","colorMask","disableVertexAttribArray","drawArrays","drawElements","enableVertexAttribArray","scissor","uniform1f","uniform1fv","uniform1i","uniform1iv","uniform2f","uniform2fv","uniform2i","uniform2iv","uniform3f","uniform3fv","uniform3i","uniform3iv","uniform4f","uniform4fv","uniform4i","uniform4iv","uniformMatrix2fv","uniformMatrix3fv","uniformMatrix4fv","vertexAttrib1f","vertexAttrib1fv","vertexAttrib2f","vertexAttrib2fv","vertexAttrib3f","vertexAttrib3fv","vertexAttrib4f","vertexAttrib4fv","vertexAttribPointer","viewport","drawingBufferFormat","RGB8","RGBA8","drawingBufferStorage","makeXRCompatible","texElementSubImage2D"],"keys2":["canvas","drawingBufferWidth","drawingBufferHeight","drawingBufferColorSpace","unpackColorSpace","DEPTH_BUFFER_BIT","STENCIL_BUFFER_BIT","COLOR_BUFFER_BIT","POINTS","LINES","LINE_LOOP","LINE_STRIP","TRIANGLES","TRIANGLE_STRIP","TRIANGLE_FAN","ZERO","ONE","SRC_COLOR","ONE_MINUS_SRC_COLOR","SRC_ALPHA","ONE_MINUS_SRC_ALPHA","DST_ALPHA","ONE_MINUS_DST_ALPHA","DST_COLOR","ONE_MINUS_DST_COLOR","SRC_ALPHA_SATURATE","FUNC_ADD","BLEND_EQUATION","BLEND_EQUATION_RGB","BLEND_EQUATION_ALPHA","FUNC_SUBTRACT","FUNC_REVERSE_SUBTRACT","BLEND_DST_RGB","BLEND_SRC_RGB","BLEND_DST_ALPHA","BLEND_SRC_ALPHA","CONSTANT_COLOR","ONE_MINUS_CONSTANT_COLOR","CONSTANT_ALPHA","ONE_MINUS_CONSTANT_ALPHA","BLEND_COLOR","ARRAY_BUFFER","ELEMENT_ARRAY_BUFFER","ARRAY_BUFFER_BINDING","ELEMENT_ARRAY_BUFFER_BINDING","STREAM_DRAW","STATIC_DRAW","DYNAMIC_DRAW","BUFFER_SIZE","BUFFER_USAGE","CURRENT_VERTEX_ATTRIB","FRONT","BACK","FRONT_AND_BACK","TEXTURE_2D","CULL_FACE","BLEND","DITHER","STENCIL_TEST","DEPTH_TEST","SCISSOR_TEST","POLYGON_OFFSET_FILL","SAMPLE_ALPHA_TO_COVERAGE","SAMPLE_COVERAGE","NO_ERROR","INVALID_ENUM","INVALID_VALUE","INVALID_OPERATION","OUT_OF_MEMORY","CW","CCW","LINE_WIDTH","ALIASED_POINT_SIZE_RANGE","ALIASED_LINE_WIDTH_RANGE","CULL_FACE_MODE","FRONT_FACE","DEPTH_RANGE","DEPTH_WRITEMASK","DEPTH_CLEAR_VALUE","DEPTH_FUNC","STENCIL_CLEAR_VALUE","STENCIL_FUNC","STENCIL_FAIL","STENCIL_PASS_DEPTH_FAIL","STENCIL_PASS_DEPTH_PASS","STENCIL_REF","STENCIL_VALUE_MASK","STENCIL_WRITEMASK","STENCIL_BACK_FUNC","STENCIL_BACK_FAIL","STENCIL_BACK_PASS_DEPTH_FAIL","STENCIL_BACK_PASS_DEPTH_PASS","STENCIL_BACK_REF","STENCIL_BACK_VALUE_MASK","STENCIL_BACK_WRITEMASK","VIEWPORT","SCISSOR_BOX","COLOR_CLEAR_VALUE","COLOR_WRITEMASK","UNPACK_ALIGNMENT","PACK_ALIGNMENT","MAX_TEXTURE_SIZE","MAX_VIEWPORT_DIMS","SUBPIXEL_BITS","RED_BITS","GREEN_BITS","BLUE_BITS","ALPHA_BITS","DEPTH_BITS","STENCIL_BITS","POLYGON_OFFSET_UNITS","POLYGON_OFFSET_FACTOR","TEXTURE_BINDING_2D","SAMPLE_BUFFERS","SAMPLES","SAMPLE_COVERAGE_VALUE","SAMPLE_COVERAGE_INVERT","COMPRESSED_TEXTURE_FORMATS","DONT_CARE","FASTEST","NICEST","GENERATE_MIPMAP_HINT","BYTE","UNSIGNED_BYTE","SHORT","UNSIGNED_SHORT","INT","UNSIGNED_INT","FLOAT","DEPTH_COMPONENT","ALPHA","RGB","RGBA","LUMINANCE","LUMINANCE_ALPHA","UNSIGNED_SHORT_4_4_4_4","UNSIGNED_SHORT_5_5_5_1","UNSIGNED_SHORT_5_6_5","FRAGMENT_SHADER","VERTEX_SHADER","MAX_VERTEX_ATTRIBS","MAX_VERTEX_UNIFORM_VECTORS","MAX_VARYING_VECTORS","MAX_COMBINED_TEXTURE_IMAGE_UNITS","MAX_VERTEX_TEXTURE_IMAGE_UNITS","MAX_TEXTURE_IMAGE_UNITS","MAX_FRAGMENT_UNIFORM_VECTORS","SHADER_TYPE","DELETE_STATUS","LINK_STATUS","VALIDATE_STATUS","ATTACHED_SHADERS","ACTIVE_UNIFORMS","ACTIVE_ATTRIBUTES","SHADING_LANGUAGE_VERSION","CURRENT_PROGRAM","NEVER","LESS","EQUAL","LEQUAL","GREATER","NOTEQUAL","GEQUAL","ALWAYS","KEEP","REPLACE","INCR","DECR","INVERT","INCR_WRAP","DECR_WRAP","VENDOR","RENDERER","VERSION","NEAREST","LINEAR","NEAREST_MIPMAP_NEAREST","LINEAR_MIPMAP_NEAREST","NEAREST_MIPMAP_LINEAR","LINEAR_MIPMAP_LINEAR","TEXTURE_MAG_FILTER","TEXTURE_MIN_FILTER","TEXTURE_WRAP_S","TEXTURE_WRAP_T","TEXTURE","TEXTURE_CUBE_MAP","TEXTURE_BINDING_CUBE_MAP","TEXTURE_CUBE_MAP_POSITIVE_X","TEXTURE_CUBE_MAP_NEGATIVE_X","TEXTURE_CUBE_MAP_POSITIVE_Y","TEXTURE_CUBE_MAP_NEGATIVE_Y","TEXTURE_CUBE_MAP_POSITIVE_Z","TEXTURE_CUBE_MAP_NEGATIVE_Z","MAX_CUBE_MAP_TEXTURE_SIZE","TEXTURE0","TEXTURE1","TEXTURE2","TEXTURE3","TEXTURE4","TEXTURE5","TEXTURE6","TEXTURE7","TEXTURE8","TEXTURE9","TEXTURE10","TEXTURE11","TEXTURE12","TEXTURE13","TEXTURE14","TEXTURE15","TEXTURE16","TEXTURE17","TEXTURE18","TEXTURE19","TEXTURE20","TEXTURE21","TEXTURE22","TEXTURE23","TEXTURE24","TEXTURE25","TEXTURE26","TEXTURE27","TEXTURE28","TEXTURE29","TEXTURE30","TEXTURE31","ACTIVE_TEXTURE","REPEAT","CLAMP_TO_EDGE","MIRRORED_REPEAT","FLOAT_VEC2","FLOAT_VEC3","FLOAT_VEC4","INT_VEC2","INT_VEC3","INT_VEC4","BOOL","BOOL_VEC2","BOOL_VEC3","BOOL_VEC4","FLOAT_MAT2","FLOAT_MAT3","FLOAT_MAT4","SAMPLER_2D","SAMPLER_CUBE","VERTEX_ATTRIB_ARRAY_ENABLED","VERTEX_ATTRIB_ARRAY_SIZE","VERTEX_ATTRIB_ARRAY_STRIDE","VERTEX_ATTRIB_ARRAY_TYPE","VERTEX_ATTRIB_ARRAY_NORMALIZED","VERTEX_ATTRIB_ARRAY_POINTER","VERTEX_ATTRIB_ARRAY_BUFFER_BINDING","IMPLEMENTATION_COLOR_READ_TYPE","IMPLEMENTATION_COLOR_READ_FORMAT","COMPILE_STATUS","LOW_FLOAT","MEDIUM_FLOAT","HIGH_FLOAT","LOW_INT","MEDIUM_INT","HIGH_INT","FRAMEBUFFER","RENDERBUFFER","RGBA4","RGB5_A1","RGB565","DEPTH_COMPONENT16","STENCIL_INDEX8","DEPTH_STENCIL","RENDERBUFFER_WIDTH","RENDERBUFFER_HEIGHT","RENDERBUFFER_INTERNAL_FORMAT","RENDERBUFFER_RED_SIZE","RENDERBUFFER_GREEN_SIZE","RENDERBUFFER_BLUE_SIZE","RENDERBUFFER_ALPHA_SIZE","RENDERBUFFER_DEPTH_SIZE","RENDERBUFFER_STENCIL_SIZE","FRAMEBUFFER_ATTACHMENT_OBJECT_TYPE","FRAMEBUFFER_ATTACHMENT_OBJECT_NAME","FRAMEBUFFER_ATTACHMENT_TEXTURE_LEVEL","FRAMEBUFFER_ATTACHMENT_TEXTURE_CUBE_MAP_FACE","COLOR_ATTACHMENT0","DEPTH_ATTACHMENT","STENCIL_ATTACHMENT","DEPTH_STENCIL_ATTACHMENT","NONE","FRAMEBUFFER_COMPLETE","FRAMEBUFFER_INCOMPLETE_ATTACHMENT","FRAMEBUFFER_INCOMPLETE_MISSING_ATTACHMENT","FRAMEBUFFER_INCOMPLETE_DIMENSIONS","FRAMEBUFFER_UNSUPPORTED","FRAMEBUFFER_BINDING","RENDERBUFFER_BINDING","MAX_RENDERBUFFER_SIZE","INVALID_FRAMEBUFFER_OPERATION","UNPACK_FLIP_Y_WEBGL","UNPACK_PREMULTIPLY_ALPHA_WEBGL","CONTEXT_LOST_WEBGL","UNPACK_COLORSPACE_CONVERSION_WEBGL","BROWSER_DEFAULT_WEBGL","READ_BUFFER","UNPACK_ROW_LENGTH","UNPACK_SKIP_ROWS","UNPACK_SKIP_PIXELS","PACK_ROW_LENGTH","PACK_SKIP_ROWS","PACK_SKIP_PIXELS","COLOR","DEPTH","STENCIL","RED","RGB8","RGBA8","RGB10_A2","TEXTURE_BINDING_3D","UNPACK_SKIP_IMAGES","UNPACK_IMAGE_HEIGHT","TEXTURE_3D","TEXTURE_WRAP_R","MAX_3D_TEXTURE_SIZE","UNSIGNED_INT_2_10_10_10_REV","MAX_ELEMENTS_VERTICES","MAX_ELEMENTS_INDICES","TEXTURE_MIN_LOD","TEXTURE_MAX_LOD","TEXTURE_BASE_LEVEL","TEXTURE_MAX_LEVEL","MIN","MAX","DEPTH_COMPONENT24","MAX_TEXTURE_LOD_BIAS","TEXTURE_COMPARE_MODE","TEXTURE_COMPARE_FUNC","CURRENT_QUERY","QUERY_RESULT","QUERY_RESULT_AVAILABLE","STREAM_READ","STREAM_COPY","STATIC_READ","STATIC_COPY","DYNAMIC_READ","DYNAMIC_COPY","MAX_DRAW_BUFFERS","DRAW_BUFFER0","DRAW_BUFFER1","DRAW_BUFFER2","DRAW_BUFFER3","DRAW_BUFFER4","DRAW_BUFFER5","DRAW_BUFFER6","DRAW_BUFFER7","DRAW_BUFFER8","DRAW_BUFFER9","DRAW_BUFFER10","DRAW_BUFFER11","DRAW_BUFFER12","DRAW_BUFFER13","DRAW_BUFFER14","DRAW_BUFFER15","MAX_FRAGMENT_UNIFORM_COMPONENTS","MAX_VERTEX_UNIFORM_COMPONENTS","SAMPLER_3D","SAMPLER_2D_SHADOW","FRAGMENT_SHADER_DERIVATIVE_HINT","PIXEL_PACK_BUFFER","PIXEL_UNPACK_BUFFER","PIXEL_PACK_BUFFER_BINDING","PIXEL_UNPACK_BUFFER_BINDING","FLOAT_MAT2x3","FLOAT_MAT2x4","FLOAT_MAT3x2","FLOAT_MAT3x4","FLOAT_MAT4x2","FLOAT_MAT4x3","SRGB","SRGB8","SRGB8_ALPHA8","COMPARE_REF_TO_TEXTURE","RGBA32F","RGB32F","RGBA16F","RGB16F","VERTEX_ATTRIB_ARRAY_INTEGER","MAX_ARRAY_TEXTURE_LAYERS","MIN_PROGRAM_TEXEL_OFFSET","MAX_PROGRAM_TEXEL_OFFSET","MAX_VARYING_COMPONENTS","TEXTURE_2D_ARRAY","TEXTURE_BINDING_2D_ARRAY","R11F_G11F_B10F","UNSIGNED_INT_10F_11F_11F_REV","RGB9_E5","UNSIGNED_INT_5_9_9_9_REV","TRANSFORM_FEEDBACK_BUFFER_MODE","MAX_TRANSFORM_FEEDBACK_SEPARATE_COMPONENTS","TRANSFORM_FEEDBACK_VARYINGS","TRANSFORM_FEEDBACK_BUFFER_START","TRANSFORM_FEEDBACK_BUFFER_SIZE","TRANSFORM_FEEDBACK_PRIMITIVES_WRITTEN","RASTERIZER_DISCARD","MAX_TRANSFORM_FEEDBACK_INTERLEAVED_COMPONENTS","MAX_TRANSFORM_FEEDBACK_SEPARATE_ATTRIBS","INTERLEAVED_ATTRIBS","SEPARATE_ATTRIBS","TRANSFORM_FEEDBACK_BUFFER","TRANSFORM_FEEDBACK_BUFFER_BINDING","RGBA32UI","RGB32UI","RGBA16UI","RGB16UI","RGBA8UI","RGB8UI","RGBA32I","RGB32I","RGBA16I","RGB16I","RGBA8I","RGB8I","RED_INTEGER","RGB_INTEGER","RGBA_INTEGER","SAMPLER_2D_ARRAY","SAMPLER_2D_ARRAY_SHADOW","SAMPLER_CUBE_SHADOW","UNSIGNED_INT_VEC2","UNSIGNED_INT_VEC3","UNSIGNED_INT_VEC4","INT_SAMPLER_2D","INT_SAMPLER_3D","INT_SAMPLER_CUBE","INT_SAMPLER_2D_ARRAY","UNSIGNED_INT_SAMPLER_2D","UNSIGNED_INT_SAMPLER_3D","UNSIGNED_INT_SAMPLER_CUBE","UNSIGNED_INT_SAMPLER_2D_ARRAY","DEPTH_COMPONENT32F","DEPTH32F_STENCIL8","FLOAT_32_UNSIGNED_INT_24_8_REV","FRAMEBUFFER_ATTACHMENT_COLOR_ENCODING","FRAMEBUFFER_ATTACHMENT_COMPONENT_TYPE","FRAMEBUFFER_ATTACHMENT_RED_SIZE","FRAMEBUFFER_ATTACHMENT_GREEN_SIZE","FRAMEBUFFER_ATTACHMENT_BLUE_SIZE","FRAMEBUFFER_ATTACHMENT_ALPHA_SIZE","FRAMEBUFFER_ATTACHMENT_DEPTH_SIZE","FRAMEBUFFER_ATTACHMENT_STENCIL_SIZE","FRAMEBUFFER_DEFAULT","UNSIGNED_INT_24_8","DEPTH24_STENCIL8","UNSIGNED_NORMALIZED","DRAW_FRAMEBUFFER_BINDING","READ_FRAMEBUFFER","DRAW_FRAMEBUFFER","READ_FRAMEBUFFER_BINDING","RENDERBUFFER_SAMPLES","FRAMEBUFFER_ATTACHMENT_TEXTURE_LAYER","MAX_COLOR_ATTACHMENTS","COLOR_ATTACHMENT1","COLOR_ATTACHMENT2","COLOR_ATTACHMENT3","COLOR_ATTACHMENT4","COLOR_ATTACHMENT5","COLOR_ATTACHMENT6","COLOR_ATTACHMENT7","COLOR_ATTACHMENT8","COLOR_ATTACHMENT9","COLOR_ATTACHMENT10","COLOR_ATTACHMENT11","COLOR_ATTACHMENT12","COLOR_ATTACHMENT13","COLOR_ATTACHMENT14","COLOR_ATTACHMENT15","FRAMEBUFFER_INCOMPLETE_MULTISAMPLE","MAX_SAMPLES","HALF_FLOAT","RG","RG_INTEGER","R8","RG8","R16F","R32F","RG16F","RG32F","R8I","R8UI","R16I","R16UI","R32I","R32UI","RG8I","RG8UI","RG16I","RG16UI","RG32I","RG32UI","VERTEX_ARRAY_BINDING","R8_SNORM","RG8_SNORM","RGB8_SNORM","RGBA8_SNORM","SIGNED_NORMALIZED","COPY_READ_BUFFER","COPY_WRITE_BUFFER","COPY_READ_BUFFER_BINDING","COPY_WRITE_BUFFER_BINDING","UNIFORM_BUFFER","UNIFORM_BUFFER_BINDING","UNIFORM_BUFFER_START","UNIFORM_BUFFER_SIZE","MAX_VERTEX_UNIFORM_BLOCKS","MAX_FRAGMENT_UNIFORM_BLOCKS","MAX_COMBINED_UNIFORM_BLOCKS","MAX_UNIFORM_BUFFER_BINDINGS","MAX_UNIFORM_BLOCK_SIZE","MAX_COMBINED_VERTEX_UNIFORM_COMPONENTS","MAX_COMBINED_FRAGMENT_UNIFORM_COMPONENTS","UNIFORM_BUFFER_OFFSET_ALIGNMENT","ACTIVE_UNIFORM_BLOCKS","UNIFORM_TYPE","UNIFORM_SIZE","UNIFORM_BLOCK_INDEX","UNIFORM_OFFSET","UNIFORM_ARRAY_STRIDE","UNIFORM_MATRIX_STRIDE","UNIFORM_IS_ROW_MAJOR","UNIFORM_BLOCK_BINDING","UNIFORM_BLOCK_DATA_SIZE","UNIFORM_BLOCK_ACTIVE_UNIFORMS","UNIFORM_BLOCK_ACTIVE_UNIFORM_INDICES","UNIFORM_BLOCK_REFERENCED_BY_VERTEX_SHADER","UNIFORM_BLOCK_REFERENCED_BY_FRAGMENT_SHADER","INVALID_INDEX","MAX_VERTEX_OUTPUT_COMPONENTS","MAX_FRAGMENT_INPUT_COMPONENTS","MAX_SERVER_WAIT_TIMEOUT","OBJECT_TYPE","SYNC_CONDITION","SYNC_STATUS","SYNC_FLAGS","SYNC_FENCE","SYNC_GPU_COMMANDS_COMPLETE","UNSIGNALED","SIGNALED","ALREADY_SIGNALED","TIMEOUT_EXPIRED","CONDITION_SATISFIED","WAIT_FAILED","SYNC_FLUSH_COMMANDS_BIT","VERTEX_ATTRIB_ARRAY_DIVISOR","ANY_SAMPLES_PASSED","ANY_SAMPLES_PASSED_CONSERVATIVE","SAMPLER_BINDING","RGB10_A2UI","INT_2_10_10_10_REV","TRANSFORM_FEEDBACK","TRANSFORM_FEEDBACK_PAUSED","TRANSFORM_FEEDBACK_ACTIVE","TRANSFORM_FEEDBACK_BINDING","TEXTURE_IMMUTABLE_FORMAT","MAX_ELEMENT_INDEX","TEXTURE_IMMUTABLE_LEVELS","TIMEOUT_IGNORED","MAX_CLIENT_WAIT_TIMEOUT_WEBGL","activeTexture","attachShader","beginQuery","beginTransformFeedback","bindAttribLocation","bindBufferBase","bindBufferRange","bindRenderbuffer","bindSampler","bindTransformFeedback","bindVertexArray","blendColor","blendEquation","blendEquationSeparate","blendFunc","blendFuncSeparate","blitFramebuffer","bufferData","bufferSubData","checkFramebufferStatus","clientWaitSync","compileShader","compressedTexImage2D","compressedTexImage3D","compressedTexSubImage2D","compressedTexSubImage3D","copyBufferSubData","copyTexImage2D","copyTexSubImage2D","copyTexSubImage3D","createBuffer","createFramebuffer","createProgram","createQuery","createRenderbuffer","createSampler","createShader","createTexture","createTransformFeedback","createVertexArray","cullFace","deleteBuffer","deleteFramebuffer","deleteProgram","deleteQuery","deleteRenderbuffer","deleteSampler","deleteShader","deleteSync","deleteTexture","deleteTransformFeedback","deleteVertexArray","depthFunc","depthMask","depthRange","detachShader","disable","drawArraysInstanced","drawElementsInstanced","drawRangeElements","enable","endQuery","endTransformFeedback","fenceSync","finish","flush","framebufferRenderbuffer","framebufferTexture2D","framebufferTextureLayer","frontFace","generateMipmap","getActiveAttrib","getActiveUniform","getActiveUniformBlockName","getActiveUniformBlockParameter","getActiveUniforms","getAttachedShaders","getAttribLocation","getBufferParameter","getBufferSubData","getContextAttributes","getError","getExtension","getFragDataLocation","getFramebufferAttachmentParameter","getIndexedParameter","getInternalformatParameter","getParameter","getProgramInfoLog","getProgramParameter","getQuery","getQueryParameter","getRenderbufferParameter","getSamplerParameter","getShaderInfoLog","getShaderParameter","getShaderPrecisionFormat","getShaderSource","getSupportedExtensions","getSyncParameter","getTexParameter","getTransformFeedbackVarying","getUniform","getUniformBlockIndex","getUniformIndices","getUniformLocation","getVertexAttrib","getVertexAttribOffset","hint","invalidateFramebuffer","invalidateSubFramebuffer","isBuffer","isContextLost","isEnabled","isFramebuffer","isProgram","isQuery","isRenderbuffer","isSampler","isShader","isSync","isTexture","isTransformFeedback","isVertexArray","lineWidth","linkProgram","pauseTransformFeedback","pixelStorei","polygonOffset","readBuffer","readPixels","renderbufferStorage","renderbufferStorageMultisample","resumeTransformFeedback","sampleCoverage","samplerParameterf","samplerParameteri","shaderSource","stencilFunc","stencilFuncSeparate","stencilMask","stencilMaskSeparate","stencilOp","stencilOpSeparate","texImage2D","texImage3D","texParameterf","texParameteri","texStorage2D","texStorage3D","texSubImage2D","texSubImage3D","transformFeedbackVaryings","uniform1ui","uniform2ui","uniform3ui","uniform4ui","uniformBlockBinding","useProgram","validateProgram","vertexAttribDivisor","vertexAttribI4i","vertexAttribI4ui","vertexAttribIPointer","waitSync","bindBuffer","bindFramebuffer","bindTexture","clear","clearBufferfi","clearBufferfv","clearBufferiv","clearBufferuiv","clearColor","clearDepth","clearStencil","colorMask","disableVertexAttribArray","drawArrays","drawBuffers","drawElements","enableVertexAttribArray","scissor","uniform1f","uniform1fv","uniform1i","uniform1iv","uniform1uiv","uniform2f","uniform2fv","uniform2i","uniform2iv","uniform2uiv","uniform3f","uniform3fv","uniform3i","uniform3iv","uniform3uiv","uniform4f","uniform4fv","uniform4i","uniform4iv","uniform4uiv","uniformMatrix2fv","uniformMatrix2x3fv","uniformMatrix2x4fv","uniformMatrix3fv","uniformMatrix3x2fv","uniformMatrix3x4fv","uniformMatrix4fv","uniformMatrix4x2fv","uniformMatrix4x3fv","vertexAttrib1f","vertexAttrib1fv","vertexAttrib2f","vertexAttrib2fv","vertexAttrib3f","vertexAttrib3fv","vertexAttrib4f","vertexAttrib4fv","vertexAttribI4iv","vertexAttribI4uiv","vertexAttribPointer","viewport","drawingBufferFormat","drawingBufferStorage","makeXRCompatible","texElementSubImage2D"]};

  const st = new WeakMap(); // context → its state
  const info = new WeakMap(); // GL object wrapper → { s, id, kind }
  const C = Object.assign({}, D.c1, D.c2);

  // ---- interfaces ---------------------------------------------------------------------------
  const illegal = (name) => { throw new TypeError(`Failed to construct '${name}': Illegal constructor`); };
  function iface(name, parent, members) {
    const ctor = { [name]: function () { illegal(name); } }[name];
    const proto = Object.create(parent ? parent.prototype : Object.prototype);
    Object.defineProperty(proto, 'constructor', { value: ctor, writable: true, configurable: true });
    Object.defineProperty(proto, Symbol.toStringTag, { value: name, configurable: true });
    ctor.prototype = proto;
    Object.defineProperty(ctor, 'prototype', { writable: false });
    if (parent) Object.setPrototypeOf(ctor, parent);
    if (members) Object.defineProperties(proto, members);
    return ctor;
  }
  const WebGLObject = iface('WebGLObject');
  const KINDS = {
    buffer: iface('WebGLBuffer', WebGLObject), framebuffer: iface('WebGLFramebuffer', WebGLObject), program: iface('WebGLProgram', WebGLObject),
    renderbuffer: iface('WebGLRenderbuffer', WebGLObject), shader: iface('WebGLShader', WebGLObject), texture: iface('WebGLTexture', WebGLObject),
    vertexArray: iface('WebGLVertexArrayObject', WebGLObject), query: iface('WebGLQuery', WebGLObject), sampler: iface('WebGLSampler', WebGLObject),
    sync: iface('WebGLSync', WebGLObject), transformFeedback: iface('WebGLTransformFeedback', WebGLObject),
  };
  const priv = new WeakMap();
  const getter = (k) => ({ get() { return priv.get(this)?.[k]; }, enumerable: true, configurable: true });
  const WebGLUniformLocation = iface('WebGLUniformLocation');
  const WebGLActiveInfo = iface('WebGLActiveInfo', null, { size: getter('size'), type: getter('type'), name: getter('name') });
  const WebGLShaderPrecisionFormat = iface('WebGLShaderPrecisionFormat', null, { rangeMin: getter('rangeMin'), rangeMax: getter('rangeMax'), precision: getter('precision') });
  const make = (C, fields) => { const o = Object.create(C.prototype); priv.set(o, fields); return o; };
  class WebGLContextEvent extends g.Event {
    constructor(type, init) {
      if (arguments.length === 0) throw new TypeError("Failed to construct 'WebGLContextEvent': 1 argument required, but only 0 present.");
      super(type, init);
      priv.set(this, { statusMessage: init && init.statusMessage !== undefined ? String(init.statusMessage) : '' });
    }
    get statusMessage() { return priv.get(this).statusMessage; }
  }
  Object.defineProperty(WebGLContextEvent.prototype, Symbol.toStringTag, { value: 'WebGLContextEvent', configurable: true });
  Object.defineProperty(WebGLContextEvent.prototype, 'statusMessage', Object.assign(Object.getOwnPropertyDescriptor(WebGLContextEvent.prototype, 'statusMessage'), { enumerable: true }));

  // ---- helpers ------------------------------------------------------------------------------
  const S = (cx) => {
    const s = st.get(cx);
    if (!s) throw new TypeError('Illegal invocation');
    return s;
  };
  const call = (s, op, ...a) => H('gl', s.canvas, op, ...a);
  const synth = (s, code) => call(s, 'synthError', code);
  const ctxName = (s) => s.webgl2 ? 'WebGL2RenderingContext' : 'WebGLRenderingContext';
  const fail = (s, m) => `Failed to execute '${m}' on '${ctxName(s)}'`;
  const isView = (v) => ArrayBuffer.isView(v) && !(v instanceof DataView) || v instanceof DataView;
  const bytesOf = (v) => v instanceof ArrayBuffer ? new Uint8Array(v) : new Uint8Array(v.buffer, v.byteOffset, v.byteLength);
  const latin1 = (u8) => bytesToStr(u8);
  function wrap(s, kind, id) {
    if (!id) return null;
    const key = kind + ':' + id;
    let o = s.objs.get(key);
    if (!o) {
      o = Object.create(KINDS[kind].prototype);
      info.set(o, { s, id, kind });
      s.objs.set(key, o);
    }
    return o;
  }
  // What create* returns on a lost context: an object, as Chrome returns,
  // belonging to no context (using it later is INVALID_OPERATION).
  const DEAD = {};
  function dead(kind) {
    const o = Object.create(KINDS[kind].prototype);
    info.set(o, { s: DEAD, id: 0, kind });
    return o;
  }
  // A GL object argument → its id; 0 for null; undefined (with the GL
  // error recorded) for another context's object.
  function oid(s, v, kind, m, pos, nullable) {
    if (v === null || v === undefined) {
      if (nullable) return 0;
      throw new TypeError(`${fail(s, m)}: parameter ${pos} is not of type '${KINDS[kind].name}'.`);
    }
    const i = info.get(v);
    if (!(v instanceof KINDS[kind]) || !i || i.kind !== kind) throw new TypeError(`${fail(s, m)}: parameter ${pos} is not of type '${KINDS[kind].name}'.`);
    if (i.s !== s) { synth(s, C.INVALID_OPERATION); return undefined; }
    return i.id;
  }
  // Results: tagged arrays become typed arrays, object references wrappers.
  function out(s, v) {
    if (!Array.isArray(v)) return v;
    switch (v[0]) {
      case 'F': return new Float32Array(v.slice(1));
      case 'I': return new Int32Array(v.slice(1));
      case 'U': return new Uint32Array(v.slice(1));
      case 'B': return v.slice(1);
      case 'o': return wrap(s, v[1], v[2]);
      default: return v.map((x) => out(s, x));
    }
  }
  const E = (x) => x >>> 0; // GLenum, GLuint, GLbitfield
  const Int = (x) => x | 0; // GLint, GLsizei
  const Num = (x) => +x; // GLfloat, GLclampf
  const Long = (x) => { x = Number(x); return Number.isFinite(x) ? Math.trunc(x) : 0; }; // GLintptr, GLsizeiptr
  // The typed array a pixel type needs (WebGL §5.14.8, WebGL 2 §3.7.6).
  function viewFits(type, v) {
    switch (type) {
      case C.UNSIGNED_BYTE: return v instanceof Uint8Array || v instanceof Uint8ClampedArray;
      case C.BYTE: return v instanceof Int8Array;
      case C.FLOAT: return v instanceof Float32Array;
      case C.HALF_FLOAT: case 0x8D61: case C.UNSIGNED_SHORT: case C.UNSIGNED_SHORT_5_6_5: case C.UNSIGNED_SHORT_4_4_4_4: case C.UNSIGNED_SHORT_5_5_5_1: return v instanceof Uint16Array;
      case C.SHORT: return v instanceof Int16Array;
      case C.INT: return v instanceof Int32Array;
      case C.UNSIGNED_INT: case C.UNSIGNED_INT_2_10_10_10_REV: case C.UNSIGNED_INT_10F_11F_11F_REV: case C.UNSIGNED_INT_5_9_9_9_REV: case C.UNSIGNED_INT_24_8: return v instanceof Uint32Array;
      default: return true;
    }
  }
  // Numbers from a sequence or typed array, from srcOffset for srcLength.
  function seq(s, m, v, pos, off, len) {
    if (v === null || typeof v !== 'object') throw new TypeError(`${fail(s, m)}: parameter ${pos} is not of type '${m.includes('i') && !m.includes('Matrix') ? 'Int32Array' : 'Float32Array'}'.`);
    let a = ArrayBuffer.isView(v) ? v : Array.from(v);
    off = off >>> 0; len = len >>> 0;
    if (off > a.length || (len && off + len > a.length)) { synth(s, C.INVALID_VALUE); return null; }
    a = a.slice(off, len ? off + len : a.length);
    return Array.from(a, Number);
  }

  // ---- the context's methods -----------------------------------------------------------------
  const M = {}; // WebGL 1 and 2
  const M2 = {}; // WebGL 2 only

  // State, capabilities and errors.
  Object.assign(M, {
    getError() {
      const s = S(this);
      if (s.lost) { const e = s.lostError; s.lostError = 0; return e; }
      return call(s, 'getError');
    },
    isContextLost() { return S(this).lost; },
    getContextAttributes() {
      const s = S(this);
      if (s.lost) return null;
      return Object.assign({}, s.attrs);
    },
    getSupportedExtensions() { const s = S(this); return s.lost ? null : supported(s).slice(); },
    getExtension(name) {
      const s = S(this);
      if (arguments.length < 1) throw new TypeError(`${fail(s, 'getExtension')}: 1 argument required, but only 0 present.`);
      if (s.lost) return null;
      const want = String(name).toLowerCase();
      const found = supported(s).find((e) => e.toLowerCase() === want);
      if (!found) return null;
      let e = s.exts.get(found);
      if (!e) {
        e = extension(s, found);
        s.exts.set(found, e);
        call(s, 'enableExtension', found);
      }
      return e;
    },
    getParameter(pname) {
      const s = S(this);
      pname = E(pname);
      switch (pname) {
        case 0x9245: case 0x9246: // UNMASKED_VENDOR_WEBGL, UNMASKED_RENDERER_WEBGL
          if (!s.exts.has('WEBGL_debug_renderer_info')) break;
          return call(s, 'unmasked')[pname - 0x9245];
        case C.MAX_TEXTURE_MAX_ANISOTROPY_EXT:
          if (!s.exts.has('EXT_texture_filter_anisotropic')) { synth(s, C.INVALID_ENUM); return null; }
          break;
      }
      return out(s, call(s, 'getParameter', pname));
    },
    getShaderPrecisionFormat(shadertype, precisiontype) {
      const s = S(this);
      shadertype = E(shadertype); precisiontype = E(precisiontype);
      if (s.lost) return null;
      if ((shadertype !== C.VERTEX_SHADER && shadertype !== C.FRAGMENT_SHADER) || precisiontype < C.LOW_FLOAT || precisiontype > C.HIGH_INT) {
        synth(s, C.INVALID_ENUM);
        return null;
      }
      const float = precisiontype <= C.HIGH_FLOAT;
      return make(WebGLShaderPrecisionFormat, float ? { rangeMin: 127, rangeMax: 127, precision: 23 } : { rangeMin: 31, rangeMax: 30, precision: 0 });
    },
    makeXRCompatible() { return Promise.resolve(); },
    drawingBufferStorage(format, width, height) {
      const s = S(this);
      if (E(format) !== C.RGBA8 && E(format) !== C.SRGB8_ALPHA8) { synth(s, C.INVALID_ENUM); return; }
      call(s, 'glResize', Int(width), Int(height));
    },
    texElementSubImage2D() {},
  });
  for (const [name, conv] of [
    ['activeTexture', [E]], ['blendColor', [Num, Num, Num, Num]], ['blendEquation', [E]], ['blendEquationSeparate', [E, E]], ['blendFunc', [E, E]],
    ['blendFuncSeparate', [E, E, E, E]], ['clearColor', [Num, Num, Num, Num]], ['clearDepth', [Num]], ['clearStencil', [Int]],
    ['colorMask', [Boolean, Boolean, Boolean, Boolean]], ['cullFace', [E]], ['depthFunc', [E]], ['depthMask', [Boolean]], ['depthRange', [Num, Num]],
    ['disable', [E]], ['enable', [E]], ['frontFace', [E]], ['hint', [E, E]], ['lineWidth', [Num]], ['pixelStorei', [E, Int]], ['polygonOffset', [Num, Num]],
    ['sampleCoverage', [Num, Boolean]], ['scissor', [Int, Int, Int, Int]], ['viewport', [Int, Int, Int, Int]], ['stencilFunc', [E, Int, E]],
    ['stencilFuncSeparate', [E, E, Int, E]], ['stencilMask', [E]], ['stencilMaskSeparate', [E, E]], ['stencilOp', [E, E, E]],
    ['stencilOpSeparate', [E, E, E, E]], ['clear', [E]], ['finish', []], ['flush', []], ['enableVertexAttribArray', [E]], ['disableVertexAttribArray', [E]],
    ['drawArrays', [E, Int, Int]], ['generateMipmap', [E]], ['renderbufferStorage', [E, E, Int, Int]], ['getVertexAttribOffset', [E, E]],
  ]) {
    M[name] = { [name](...a) {
      const s = S(this);
      if (s.lost) return name === 'getVertexAttribOffset' ? 0 : undefined;
      return call(s, name, ...conv.map((c, i) => c(a[i])));
    } }[name];
  }
  M.isEnabled = function isEnabled(cap) { const s = S(this); return s.lost ? false : call(s, 'isEnabled', E(cap)); };
  M.checkFramebufferStatus = function checkFramebufferStatus(target) { const s = S(this); return s.lost ? 0 : call(s, 'checkFramebufferStatus', E(target)); };
  M.drawElements = function drawElements(mode, count, type, offset) { const s = S(this); if (!s.lost) call(s, 'drawElements', E(mode), Int(count), E(type), Long(offset)); };

  // Objects: create, delete, is, bind.
  const OBJ = { Buffer: 'buffer', Framebuffer: 'framebuffer', Program: 'program', Renderbuffer: 'renderbuffer', Shader: 'shader', Texture: 'texture' };
  const OBJ2 = { VertexArray: 'vertexArray', Query: 'query', Sampler: 'sampler', TransformFeedback: 'transformFeedback' };
  function objectMethods(table, into) {
    for (const [Name, kind] of Object.entries(table)) {
      if (Name !== 'Shader' && Name !== 'TransformFeedback') {
        into['create' + Name] = { ['create' + Name]() { const s = S(this); return s.lost ? dead(kind) : wrap(s, kind, call(s, 'create' + Name)); } }['create' + Name];
      }
      into['delete' + Name] = { ['delete' + Name](o) {
        const s = S(this);
        if (s.lost) return;
        const id = oid(s, o, kind, 'delete' + Name, 1, true);
        if (id) call(s, 'delete' + Name, id);
      } }['delete' + Name];
      into['is' + Name] = { ['is' + Name](o) {
        const s = S(this);
        if (s.lost || o === null || o === undefined) return false;
        const i = info.get(o);
        if (!(o instanceof KINDS[kind])) throw new TypeError(`${fail(s, 'is' + Name)}: parameter 1 is not of type '${KINDS[kind].name}'.`);
        if (!i || i.s !== s) return false;
        return call(s, 'is' + Name, i.id);
      } }['is' + Name];
    }
  }
  objectMethods(OBJ, M);
  objectMethods(OBJ2, M2);
  M.createShader = function createShader(type) { const s = S(this); return s.lost ? dead('shader') : wrap(s, 'shader', call(s, 'createShader', E(type))); };
  M2.createTransformFeedback = function createTransformFeedback() { const s = S(this); return s.lost ? dead('transformFeedback') : wrap(s, 'transformFeedback', s.next = (s.next || 1e9) + 1); };
  M2.isTransformFeedback = function isTransformFeedback(o) { return o instanceof KINDS.transformFeedback && info.get(o)?.s === S(this); };
  M2.deleteTransformFeedback = function deleteTransformFeedback() {};
  for (const [name, kind, pos] of [['bindBuffer', 'buffer', 2], ['bindFramebuffer', 'framebuffer', 2], ['bindRenderbuffer', 'renderbuffer', 2], ['bindTexture', 'texture', 2]]) {
    M[name] = { [name](target, o) {
      const s = S(this);
      if (s.lost) return;
      const id = oid(s, o, kind, name, pos, true);
      if (id !== undefined) call(s, name, E(target), id);
    } }[name];
  }
  M2.bindVertexArray = function bindVertexArray(o) { const s = S(this); if (s.lost) return; const id = oid(s, o, 'vertexArray', 'bindVertexArray', 1, true); if (id !== undefined) call(s, 'bindVertexArray', id); };
  M2.bindSampler = function bindSampler(unit, o) { const s = S(this); if (s.lost) return; const id = oid(s, o, 'sampler', 'bindSampler', 2, true); if (id !== undefined) call(s, 'bindSampler', E(unit), id); };
  M2.bindTransformFeedback = function bindTransformFeedback() {};
  M2.bindBufferBase = function bindBufferBase(target, index, o) { const s = S(this); if (s.lost) return; const id = oid(s, o, 'buffer', 'bindBufferBase', 3, true); if (id !== undefined) call(s, 'bindBufferBase', E(target), E(index), id); };
  M2.bindBufferRange = function bindBufferRange(target, index, o, offset, size) { const s = S(this); if (s.lost) return; const id = oid(s, o, 'buffer', 'bindBufferRange', 3, true); if (id !== undefined) call(s, 'bindBufferRange', E(target), E(index), id, Long(offset), Long(size)); };
  M.useProgram = function useProgram(o) { const s = S(this); if (s.lost) return; const id = oid(s, o, 'program', 'useProgram', 1, true); if (id !== undefined) call(s, 'useProgram', id); };

  // Buffers.
  Object.assign(M, {
    bufferData(target, data, usage, srcOffset, length) {
      const s = S(this);
      if (s.lost) return;
      if (data === null) { synth(s, C.INVALID_VALUE); return; }
      let d;
      if (typeof data === 'object' && (data instanceof ArrayBuffer || ArrayBuffer.isView(data))) {
        let b = bytesOf(data);
        if (ArrayBuffer.isView(data) && arguments.length > 3) {
          const per = data.BYTES_PER_ELEMENT || 1;
          const off = (srcOffset >>> 0) * per;
          const len = length === undefined || length === 0 ? b.length - off : (length >>> 0) * per;
          if (off > b.length || off + len > b.length) { synth(s, C.INVALID_VALUE); return; }
          b = b.subarray(off, off + len);
        }
        d = latin1(b);
      } else {
        d = Long(data);
        if (d < 0) { synth(s, C.INVALID_VALUE); return; }
      }
      call(s, 'bufferData', E(target), d, E(usage));
    },
    bufferSubData(target, offset, data, srcOffset, length) {
      const s = S(this);
      if (s.lost) return;
      if (data === null || typeof data !== 'object' || !(data instanceof ArrayBuffer || ArrayBuffer.isView(data))) {
        throw new TypeError(`${fail(s, 'bufferSubData')}: parameter 3 is not of type '(ArrayBuffer or ArrayBufferView)'.`);
      }
      let b = bytesOf(data);
      if (ArrayBuffer.isView(data) && arguments.length > 3) {
        const per = data.BYTES_PER_ELEMENT || 1;
        const off = (srcOffset >>> 0) * per;
        const len = length === undefined || length === 0 ? b.length - off : (length >>> 0) * per;
        if (off > b.length || off + len > b.length) { synth(s, C.INVALID_VALUE); return; }
        b = b.subarray(off, off + len);
      }
      if (Long(offset) < 0) { synth(s, C.INVALID_VALUE); return; }
      call(s, 'bufferSubData', E(target), Long(offset), latin1(b));
    },
    getBufferParameter(target, pname) { const s = S(this); return s.lost ? null : call(s, 'getBufferParameter', E(target), E(pname)); },
  });
  Object.assign(M2, {
    copyBufferSubData(r, w, ro, wo, size) { const s = S(this); if (!s.lost) call(s, 'copyBufferSubData', E(r), E(w), Long(ro), Long(wo), Long(size)); },
    getBufferSubData(target, offset, dst, dstOffset, length) {
      const s = S(this);
      if (s.lost) return;
      if (!ArrayBuffer.isView(dst)) throw new TypeError(`${fail(s, 'getBufferSubData')}: parameter 3 is not of type 'ArrayBufferView'.`);
      const per = dst.BYTES_PER_ELEMENT || 1;
      const off = (dstOffset >>> 0) * per;
      const all = bytesOf(dst);
      const len = length ? (length >>> 0) * per : all.length - off;
      if (off + len > all.length) { synth(s, C.INVALID_VALUE); return; }
      const r = call(s, 'getBufferSubData', E(target), Long(offset), len);
      if (typeof r === 'string') all.set(strToBytes(r), off);
    },
  });

  // Shaders and programs.
  Object.assign(M, {
    shaderSource(shader, source) { const s = S(this); if (s.lost) return; const id = oid(s, shader, 'shader', 'shaderSource', 1, false); if (id) call(s, 'shaderSource', id, String(source)); },
    compileShader(shader) { const s = S(this); if (s.lost) return; const id = oid(s, shader, 'shader', 'compileShader', 1, false); if (id) call(s, 'compileShader', id); },
    getShaderParameter(shader, pname) {
      const s = S(this);
      if (s.lost) return null;
      const id = oid(s, shader, 'shader', 'getShaderParameter', 1, false);
      if (!id) return null;
      if (E(pname) === 0x91B1 && s.exts.has('KHR_parallel_shader_compile')) return true; // COMPLETION_STATUS_KHR
      return call(s, 'getShaderParameter', id, E(pname));
    },
    getShaderInfoLog(shader) { const s = S(this); if (s.lost) return null; const id = oid(s, shader, 'shader', 'getShaderInfoLog', 1, false); return id ? call(s, 'getShaderInfoLog', id) : null; },
    getShaderSource(shader) { const s = S(this); if (s.lost) return null; const id = oid(s, shader, 'shader', 'getShaderSource', 1, false); return id ? call(s, 'getShaderSource', id) : null; },
    attachShader(program, shader) {
      const s = S(this);
      if (s.lost) return;
      const p = oid(s, program, 'program', 'attachShader', 1, false);
      const sh = oid(s, shader, 'shader', 'attachShader', 2, false);
      if (p && sh) call(s, 'attachShader', p, sh);
    },
    detachShader(program, shader) {
      const s = S(this);
      if (s.lost) return;
      const p = oid(s, program, 'program', 'detachShader', 1, false);
      const sh = oid(s, shader, 'shader', 'detachShader', 2, false);
      if (p && sh) call(s, 'detachShader', p, sh);
    },
    getAttachedShaders(program) {
      const s = S(this);
      if (s.lost) return null;
      const p = oid(s, program, 'program', 'getAttachedShaders', 1, false);
      return p ? call(s, 'getAttachedShaders', p).map((i) => wrap(s, 'shader', i)) : null;
    },
    linkProgram(program) { const s = S(this); if (s.lost) return; const p = oid(s, program, 'program', 'linkProgram', 1, false); if (p) call(s, 'linkProgram', p); },
    validateProgram(program) { const s = S(this); if (s.lost) return; const p = oid(s, program, 'program', 'validateProgram', 1, false); if (p) call(s, 'validateProgram', p); },
    bindAttribLocation(program, index, name) {
      const s = S(this);
      if (s.lost) return;
      const p = oid(s, program, 'program', 'bindAttribLocation', 1, false);
      if (p) call(s, 'bindAttribLocation', p, E(index), String(name));
    },
    getProgramParameter(program, pname) {
      const s = S(this);
      if (s.lost) return null;
      const p = oid(s, program, 'program', 'getProgramParameter', 1, false);
      if (!p) return null;
      if (E(pname) === 0x91B1 && s.exts.has('KHR_parallel_shader_compile')) return true;
      return call(s, 'getProgramParameter', p, E(pname));
    },
    getProgramInfoLog(program) { const s = S(this); if (s.lost) return null; const p = oid(s, program, 'program', 'getProgramInfoLog', 1, false); return p ? call(s, 'getProgramInfoLog', p) : null; },
    getAttribLocation(program, name) { const s = S(this); if (s.lost) return -1; const p = oid(s, program, 'program', 'getAttribLocation', 1, false); return p ? call(s, 'getAttribLocation', p, String(name)) : -1; },
    getActiveAttrib(program, index) { return activeInfo(this, 'getActiveAttrib', program, index); },
    getActiveUniform(program, index) { return activeInfo(this, 'getActiveUniform', program, index); },
    getUniformLocation(program, name) {
      const s = S(this);
      if (s.lost) return null;
      const p = oid(s, program, 'program', 'getUniformLocation', 1, false);
      if (!p) return null;
      const r = call(s, 'getUniformLocation', p, String(name));
      return r ? make(WebGLUniformLocation, { s, p: r[0], li: r[1], gen: r[2] }) : null;
    },
    getUniform(program, location) {
      const s = S(this);
      if (s.lost) return null;
      const p = oid(s, program, 'program', 'getUniform', 1, false);
      const l = locOf(s, 'getUniform', location, 2);
      if (!p || !l) return null;
      if (l.p !== p) { synth(s, C.INVALID_OPERATION); return null; }
      const v = call(s, 'getUniform', p, l.li);
      if (Array.isArray(v)) {
        if (v[0] === 'B') return v.slice(1);
        return out(s, v);
      }
      return v;
    },
  });
  function activeInfo(cx, m, program, index) {
    const s = S(cx);
    if (s.lost) return null;
    const p = oid(s, program, 'program', m, 1, false);
    if (!p) return null;
    const r = call(s, m, p, E(index));
    return r ? make(WebGLActiveInfo, { size: r[0], type: r[1], name: r[2] }) : null;
  }
  function locOf(s, m, loc, pos) {
    if (loc === null || loc === undefined) return null;
    if (!(loc instanceof WebGLUniformLocation)) throw new TypeError(`${fail(s, m)}: parameter ${pos} is not of type 'WebGLUniformLocation'.`);
    const l = priv.get(loc);
    if (l.s !== s) { synth(s, C.INVALID_OPERATION); return null; }
    return l;
  }
  // uniform[1234][fi], uniform[1234][fi]v, uniformMatrix*fv and WebGL 2's ui forms.
  for (const n of [1, 2, 3, 4]) {
    for (const [suffix, kind, conv, two] of [['f', 'f', Num, false], ['i', 'i', Int, false], ['ui', 'ui', E, true]]) {
      const name = `uniform${n}${suffix}`;
      (two ? M2 : M)[name] = { [name](loc, ...v) {
        const s = S(this);
        if (s.lost) return;
        const l = locOf(s, name, loc, 1);
        if (!l) return;
        call(s, 'uniform', l.p, l.li, kind, n, 1, v.slice(0, n).map(conv));
      } }[name];
      const vname = name + 'v';
      (two ? M2 : M)[vname] = { [vname](loc, data, srcOffset, srcLength) {
        const s = S(this);
        if (s.lost) return;
        const l = locOf(s, vname, loc, 1);
        const vals = seq(s, vname, data, 2, srcOffset, srcLength);
        if (!l || !vals) return;
        if (vals.length === 0 || vals.length % n) { synth(s, C.INVALID_VALUE); return; }
        call(s, 'uniform', l.p, l.li, kind, n, 1, vals);
      } }[vname];
    }
  }
  for (const [c, r] of [[2, 2], [3, 3], [4, 4], [2, 3], [2, 4], [3, 2], [3, 4], [4, 2], [4, 3]]) {
    const name = c === r ? `uniformMatrix${c}fv` : `uniformMatrix${c}x${r}fv`;
    (c === r ? M : M2)[name] = { [name](loc, transpose, data, srcOffset, srcLength) {
      const s = S(this);
      if (s.lost) return;
      const l = locOf(s, name, loc, 1);
      let vals = seq(s, name, data, 3, srcOffset, srcLength);
      if (!l || !vals) return;
      if (vals.length === 0 || vals.length % (c * r)) { synth(s, C.INVALID_VALUE); return; }
      if (transpose) {
        if (!s.webgl2) { synth(s, C.INVALID_VALUE); return; }
        // Given rows of c values; GL stores c columns of r.
        const t = [];
        for (let k = 0; k < vals.length; k += c * r) {
          for (let ci = 0; ci < c; ci++) for (let ri = 0; ri < r; ri++) t.push(vals[k + ri * c + ci]);
        }
        vals = t;
      }
      call(s, 'uniform', l.p, l.li, 'm', c, r, vals);
    } }[name];
  }

  // Vertex attributes.
  for (const n of [1, 2, 3, 4]) {
    const name = `vertexAttrib${n}f`;
    M[name] = { [name](index, ...v) {
      const s = S(this);
      if (s.lost) return;
      const x = [0, 0, 0, 1];
      for (let k = 0; k < n; k++) x[k] = Num(v[k]);
      call(s, 'vertexAttrib', E(index), 0, ...x);
    } }[name];
    M[name + 'v'] = { [name + 'v'](index, values) {
      const s = S(this);
      if (s.lost) return;
      const v = seq(s, name + 'v', values, 2);
      if (!v) return;
      if (v.length < n) { synth(s, C.INVALID_VALUE); return; }
      const x = [0, 0, 0, 1];
      for (let k = 0; k < n; k++) x[k] = v[k];
      call(s, 'vertexAttrib', E(index), 0, ...x);
    } }[name + 'v'];
  }
  Object.assign(M2, {
    vertexAttribI4i(index, x, y, z, w) { const s = S(this); if (!s.lost) call(s, 'vertexAttrib', E(index), 1, Int(x), Int(y), Int(z), Int(w)); },
    vertexAttribI4ui(index, x, y, z, w) { const s = S(this); if (!s.lost) call(s, 'vertexAttrib', E(index), 2, E(x), E(y), E(z), E(w)); },
    vertexAttribI4iv(index, v) { const s = S(this); if (s.lost) return; v = seq(s, 'vertexAttribI4iv', v, 2); if (!v) return; if (v.length < 4) { synth(s, C.INVALID_VALUE); return; } call(s, 'vertexAttrib', E(index), 1, ...v.slice(0, 4).map(Int)); },
    vertexAttribI4uiv(index, v) { const s = S(this); if (s.lost) return; v = seq(s, 'vertexAttribI4uiv', v, 2); if (!v) return; if (v.length < 4) { synth(s, C.INVALID_VALUE); return; } call(s, 'vertexAttrib', E(index), 2, ...v.slice(0, 4).map(E)); },
    vertexAttribIPointer(index, size, type, stride, offset) { const s = S(this); if (!s.lost) call(s, 'vertexAttribIPointer', E(index), Int(size), E(type), Int(stride), Long(offset)); },
    vertexAttribDivisor(index, divisor) { const s = S(this); if (!s.lost) call(s, 'vertexAttribDivisor', E(index), E(divisor)); },
    drawArraysInstanced(mode, first, count, n) { const s = S(this); if (!s.lost) call(s, 'drawArraysInstanced', E(mode), Int(first), Int(count), Int(n)); },
    drawElementsInstanced(mode, count, type, offset, n) { const s = S(this); if (!s.lost) call(s, 'drawElementsInstanced', E(mode), Int(count), E(type), Long(offset), Int(n)); },
    drawRangeElements(mode, start, end, count, type, offset) { const s = S(this); if (!s.lost) call(s, 'drawRangeElements', E(mode), E(start), E(end), Int(count), E(type), Long(offset)); },
  });
  M.vertexAttribPointer = function vertexAttribPointer(index, size, type, normalized, stride, offset) {
    const s = S(this);
    if (!s.lost) call(s, 'vertexAttribPointer', E(index), Int(size), E(type), !!normalized, Int(stride), Long(offset));
  };
  M.getVertexAttrib = function getVertexAttrib(index, pname) {
    const s = S(this);
    if (s.lost) return null;
    const v = call(s, 'getVertexAttrib', E(index), E(pname));
    if (Array.isArray(v) && v[0] !== 'o') {
      const T = v[0] === 'I' ? Int32Array : v[0] === 'U' ? Uint32Array : Float32Array;
      return new T(v.slice(1));
    }
    return out(s, v);
  };

  // Textures.
  // texImage2D(target, level, internalformat, width, height, border, format, type, pixels)
  // texImage2D(target, level, internalformat, format, type, source)
  function texImage(cx, m, dims, args) {
    const s = S(cx);
    if (s.lost) return;
    const n = args.length;
    const [target, level, internal] = [E(args[0]), Int(args[1]), E(args[2])];
    if (dims === 2 && n < 8 && n >= 6) return domUpload(s, m, target, level, internal, E(args[3]), E(args[4]), args[5], false);
    const w = Int(args[3]), h = Int(args[4]);
    const d = dims === 3 ? Int(args[5]) : 1;
    const k = dims === 3 ? 6 : 5;
    const border = Int(args[k]), format = E(args[k + 1]), type = E(args[k + 2]);
    let src = args[k + 3];
    if (src !== null && src !== undefined && typeof src === 'object' && !ArrayBuffer.isView(src)) {
      return domUpload(s, m, target, level, internal, format, type, src, false);
    }
    if (typeof src === 'number') { synth(s, C.INVALID_OPERATION); return; } // no PIXEL_UNPACK_BUFFER
    let px = null;
    if (src !== null && src !== undefined) {
      if (!viewFits(type, src)) { synth(s, C.INVALID_OPERATION); return; }
      let b = bytesOf(src);
      if (args.length > k + 4) b = b.subarray((args[k + 4] >>> 0) * (src.BYTES_PER_ELEMENT || 1));
      px = latin1(b);
    }
    call(s, 'texImage', target, level, internal, w, h, d, border, format, type, px);
  }
  // texSubImage2D(target, level, x, y, width, height, format, type, pixels)
  // texSubImage2D(target, level, x, y, format, type, source)
  function texSubImage(cx, m, dims, args) {
    const s = S(cx);
    if (s.lost) return;
    const n = args.length;
    const target = E(args[0]), level = Int(args[1]), x = Int(args[2]), y = Int(args[3]);
    if (dims === 2 && n < 9 && n >= 7) return domUpload(s, m, target, level, 0, E(args[4]), E(args[5]), args[6], true, x, y, 0);
    const z = dims === 3 ? Int(args[4]) : 0;
    const k = dims === 3 ? 5 : 4;
    const w = Int(args[k]), h = Int(args[k + 1]), d = dims === 3 ? Int(args[k + 2]) : 1;
    const f = dims === 3 ? k + 3 : k + 2;
    const format = E(args[f]), type = E(args[f + 1]);
    const src = args[f + 2];
    if (src !== null && src !== undefined && typeof src === 'object' && !ArrayBuffer.isView(src)) {
      return domUpload(s, m, target, level, 0, format, type, src, true, x, y, z);
    }
    if (src === null || src === undefined) { synth(s, C.INVALID_VALUE); return; }
    if (typeof src === 'number') { synth(s, C.INVALID_OPERATION); return; }
    if (!viewFits(type, src)) { synth(s, C.INVALID_OPERATION); return; }
    let b = bytesOf(src);
    if (args.length > f + 3) b = b.subarray((args[f + 3] >>> 0) * (src.BYTES_PER_ELEMENT || 1));
    call(s, 'texSubImage', target, level, x, y, z, w, h, d, format, type, latin1(b));
  }
  // An ImageData, image, canvas or ImageBitmap source.
  function domUpload(s, m, target, level, internal, format, type, src, sub, x, y, z) {
    let tail;
    if (src instanceof g.ImageData) {
      tail = ['bytes', src.width, src.height, latin1(new Uint8Array(src.data.buffer, src.data.byteOffset, src.data.byteLength))];
    } else if (src && typeof src === 'object' && src.data instanceof Uint8ClampedArray && typeof src.width === 'number') {
      tail = ['bytes', src.width, src.height, latin1(new Uint8Array(src.data.buffer, src.data.byteOffset, src.data.byteLength))];
    } else {
      let r;
      try {
        r = sourceOf(src, m);
      } catch (e) {
        if (e instanceof TypeError) throw new TypeError(`${fail(s, m)}: parameter ${sub ? 7 : 6} is not of type '(ImageBitmap or ImageData or HTMLImageElement or HTMLCanvasElement or HTMLVideoElement or VideoFrame or OffscreenCanvas)'.`);
        throw e;
      }
      if (!r) return; // not decoded yet (or a video without frames)
      tail = [r[0], r[1]];
    }
    const res = call(s, 'texImageDom', target, level, internal, format, type, sub, x || 0, y || 0, z || 0, ...tail);
    if (res === 'tainted') throw domError('SecurityError', `${fail(s, m)}: The image element contains cross-origin data, and may not be loaded.`);
  }
  Object.assign(M, {
    texImage2D(...a) { texImage(this, 'texImage2D', 2, a); },
    texSubImage2D(...a) { texSubImage(this, 'texSubImage2D', 2, a); },
    texParameterf(target, pname, param) { const s = S(this); if (!s.lost) call(s, 'texParameter', E(target), E(pname), Num(param)); },
    texParameteri(target, pname, param) { const s = S(this); if (!s.lost) call(s, 'texParameter', E(target), E(pname), Int(param)); },
    getTexParameter(target, pname) { const s = S(this); return s.lost ? null : call(s, 'getTexParameter', E(target), E(pname)); },
    copyTexImage2D(target, level, internal, x, y, w, h, border) { const s = S(this); if (!s.lost) call(s, 'copyTexImage2D', E(target), Int(level), E(internal), Int(x), Int(y), Int(w), Int(h), Int(border)); },
    copyTexSubImage2D(target, level, xo, yo, x, y, w, h) { const s = S(this); if (!s.lost) call(s, 'copyTexSubImage', E(target), Int(level), Int(xo), Int(yo), 0, Int(x), Int(y), Int(w), Int(h)); },
    compressedTexImage2D() { const s = S(this); if (!s.lost) synth(s, C.INVALID_ENUM); },
    compressedTexSubImage2D() { const s = S(this); if (!s.lost) synth(s, C.INVALID_ENUM); },
  });
  Object.assign(M2, {
    texImage3D(...a) { texImage(this, 'texImage3D', 3, a); },
    texSubImage3D(...a) { texSubImage(this, 'texSubImage3D', 3, a); },
    texStorage2D(target, levels, internal, w, h) { const s = S(this); if (!s.lost) call(s, 'texStorage', E(target), Int(levels), E(internal), Int(w), Int(h), 1); },
    texStorage3D(target, levels, internal, w, h, d) { const s = S(this); if (!s.lost) call(s, 'texStorage', E(target), Int(levels), E(internal), Int(w), Int(h), Int(d)); },
    copyTexSubImage3D(target, level, xo, yo, zo, x, y, w, h) { const s = S(this); if (!s.lost) call(s, 'copyTexSubImage', E(target), Int(level), Int(xo), Int(yo), Int(zo), Int(x), Int(y), Int(w), Int(h)); },
    compressedTexImage3D() { const s = S(this); if (!s.lost) synth(s, C.INVALID_ENUM); },
    compressedTexSubImage3D() { const s = S(this); if (!s.lost) synth(s, C.INVALID_ENUM); },
    samplerParameteri(o, pname, param) { const s = S(this); if (s.lost) return; const id = oid(s, o, 'sampler', 'samplerParameteri', 1, false); if (id) call(s, 'samplerParameter', id, E(pname), Int(param)); },
    samplerParameterf(o, pname, param) { const s = S(this); if (s.lost) return; const id = oid(s, o, 'sampler', 'samplerParameterf', 1, false); if (id) call(s, 'samplerParameter', id, E(pname), Num(param)); },
    getSamplerParameter(o, pname) { const s = S(this); if (s.lost) return null; const id = oid(s, o, 'sampler', 'getSamplerParameter', 1, false); return id ? call(s, 'getSamplerParameter', id, E(pname)) : null; },
  });

  // Framebuffers and renderbuffers.
  Object.assign(M, {
    framebufferTexture2D(target, attachment, textarget, texture, level) {
      const s = S(this);
      if (s.lost) return;
      const id = oid(s, texture, 'texture', 'framebufferTexture2D', 4, true);
      if (id !== undefined) call(s, 'framebufferTexture2D', E(target), E(attachment), E(textarget), id, Int(level));
    },
    framebufferRenderbuffer(target, attachment, rbtarget, rb) {
      const s = S(this);
      if (s.lost) return;
      const id = oid(s, rb, 'renderbuffer', 'framebufferRenderbuffer', 4, true);
      if (id !== undefined) call(s, 'framebufferRenderbuffer', E(target), E(attachment), E(rbtarget), id);
    },
    getFramebufferAttachmentParameter(target, attachment, pname) { const s = S(this); return s.lost ? null : out(s, call(s, 'getFramebufferAttachmentParameter', E(target), E(attachment), E(pname))); },
    getRenderbufferParameter(target, pname) { const s = S(this); return s.lost ? null : call(s, 'getRenderbufferParameter', E(target), E(pname)); },
    readPixels(x, y, width, height, format, type, pixels, dstOffset) {
      const s = S(this);
      if (s.lost) return;
      if (typeof pixels === 'number') { synth(s, C.INVALID_OPERATION); return; } // no PIXEL_PACK_BUFFER
      if (pixels === null || pixels === undefined) { synth(s, C.INVALID_VALUE); return; }
      if (!ArrayBuffer.isView(pixels)) throw new TypeError(`${fail(s, 'readPixels')}: parameter 7 is not of type 'ArrayBufferView'.`);
      type = E(type);
      if (!viewFits(type, pixels)) { synth(s, C.INVALID_OPERATION); return; }
      const r = call(s, 'readPixels', Int(x), Int(y), Int(width), Int(height), E(format), type);
      if (typeof r !== 'string') return;
      const all = bytesOf(pixels);
      const off = (dstOffset >>> 0) * (pixels.BYTES_PER_ELEMENT || 1);
      if (off + r.length > all.length) { synth(s, C.INVALID_OPERATION); return; }
      all.set(strToBytes(r), off);
    },
  });
  Object.assign(M2, {
    framebufferTextureLayer(target, attachment, texture, level, layer) {
      const s = S(this);
      if (s.lost) return;
      const id = oid(s, texture, 'texture', 'framebufferTextureLayer', 3, true);
      if (id !== undefined) call(s, 'framebufferTextureLayer', E(target), E(attachment), id, Int(level), Int(layer));
    },
    blitFramebuffer(...a) { const s = S(this); if (!s.lost) call(s, 'blitFramebuffer', ...a.slice(0, 8).map(Int), E(a[8]), E(a[9])); },
    invalidateFramebuffer() {},
    invalidateSubFramebuffer() {},
    readBuffer(src) { const s = S(this); if (!s.lost) call(s, 'readBuffer', E(src)); },
    renderbufferStorageMultisample(target, samples, internal, w, h) { const s = S(this); if (!s.lost) call(s, 'renderbufferStorageMultisample', E(target), Int(samples), E(internal), Int(w), Int(h)); },
    getInternalformatParameter(target, internal, pname) { const s = S(this); return s.lost ? null : out(s, call(s, 'getInternalformatParameter', E(target), E(internal), E(pname))); },
    drawBuffers(buffers) { const s = S(this); if (s.lost) return; call(s, 'drawBuffers', Array.from(buffers, E)); },
    clearBufferfv(buffer, drawbuffer, values, srcOffset) { clearBuffer(this, 'clearBufferfv', 'f', buffer, drawbuffer, values, srcOffset); },
    clearBufferiv(buffer, drawbuffer, values, srcOffset) { clearBuffer(this, 'clearBufferiv', 'i', buffer, drawbuffer, values, srcOffset); },
    clearBufferuiv(buffer, drawbuffer, values, srcOffset) { clearBuffer(this, 'clearBufferuiv', 'ui', buffer, drawbuffer, values, srcOffset); },
    clearBufferfi(buffer, drawbuffer, depth, stencil) { const s = S(this); if (!s.lost) call(s, 'clearBuffer', E(buffer), Int(drawbuffer), 'fi', null, Num(depth), Int(stencil)); },
    getFragDataLocation(program, name) { const s = S(this); if (s.lost) return -1; const p = oid(s, program, 'program', 'getFragDataLocation', 1, false); return p ? call(s, 'getFragDataLocation', p, String(name)) : -1; },
    getIndexedParameter(target, index) { const s = S(this); return s.lost ? null : out(s, call(s, 'getIndexedParameter', E(target), E(index))); },
    getUniformIndices(program, names) { const s = S(this); if (s.lost) return null; const p = oid(s, program, 'program', 'getUniformIndices', 1, false); return p ? call(s, 'getUniformIndices', p, Array.from(names, String)) : null; },
    getActiveUniforms(program, indices, pname) { const s = S(this); if (s.lost) return null; const p = oid(s, program, 'program', 'getActiveUniforms', 1, false); return p ? out(s, call(s, 'getActiveUniforms', p, Array.from(indices, E), E(pname))) : null; },
    getUniformBlockIndex(program, name) { const s = S(this); if (s.lost) return C.INVALID_INDEX; const p = oid(s, program, 'program', 'getUniformBlockIndex', 1, false); return p ? call(s, 'getUniformBlockIndex', p, String(name)) : C.INVALID_INDEX; },
    getActiveUniformBlockParameter(program, index, pname) { const s = S(this); if (s.lost) return null; const p = oid(s, program, 'program', 'getActiveUniformBlockParameter', 1, false); return p ? out(s, call(s, 'getActiveUniformBlockParameter', p, E(index), E(pname))) : null; },
    getActiveUniformBlockName(program, index) { const s = S(this); if (s.lost) return null; const p = oid(s, program, 'program', 'getActiveUniformBlockName', 1, false); return p ? call(s, 'getActiveUniformBlockName', p, E(index)) : null; },
    uniformBlockBinding(program, index, binding) { const s = S(this); if (s.lost) return; const p = oid(s, program, 'program', 'uniformBlockBinding', 1, false); if (p) call(s, 'uniformBlockBinding', p, E(index), E(binding)); },
    // Queries, syncs and transform feedback.
    beginQuery(target, q) { const s = S(this); if (s.lost) return; const id = oid(s, q, 'query', 'beginQuery', 2, false); if (id) call(s, 'beginQuery', E(target), id); },
    endQuery(target) { const s = S(this); if (!s.lost) call(s, 'endQuery', E(target)); },
    getQuery(target, pname) { const s = S(this); if (s.lost) return null; return wrap(s, 'query', call(s, 'getQuery', E(target), E(pname))); },
    getQueryParameter(q, pname) { const s = S(this); if (s.lost) return null; const id = oid(s, q, 'query', 'getQueryParameter', 1, false); return id ? call(s, 'getQueryParameter', id, E(pname)) : null; },
    fenceSync(condition, flags) {
      const s = S(this);
      if (s.lost) return null;
      if (E(condition) !== C.SYNC_GPU_COMMANDS_COMPLETE) { synth(s, C.INVALID_ENUM); return null; }
      if (E(flags) !== 0) { synth(s, C.INVALID_VALUE); return null; }
      // A fence signals once the task ends, as Chrome's do (the spec has a
      // sync object's status change only between tasks).
      const o = wrap(s, 'sync', call(s, 'fenceSync'));
      if (o) { const i = info.get(o); i.pending = true; addTimer(() => { i.pending = false; }, 0, [], false); }
      return o;
    },
    isSync(o) { return o instanceof KINDS.sync && info.get(o)?.s === S(this); },
    deleteSync() {},
    clientWaitSync(sync, flags, timeout) { const s = S(this); if (s.lost) return C.WAIT_FAILED; if (!oid(s, sync, 'sync', 'clientWaitSync', 1, false)) return C.WAIT_FAILED; return info.get(sync).pending ? C.TIMEOUT_EXPIRED : C.ALREADY_SIGNALED; },
    waitSync(sync) { const s = S(this); if (!s.lost) oid(s, sync, 'sync', 'waitSync', 1, false); },
    getSyncParameter(sync, pname) { const s = S(this); if (s.lost) return null; const id = oid(s, sync, 'sync', 'getSyncParameter', 1, false); if (!id) return null; return E(pname) === C.SYNC_STATUS && info.get(sync).pending ? C.UNSIGNALED : call(s, 'getSyncParameter', id, E(pname)); },
    beginTransformFeedback() { const s = S(this); if (!s.lost) synth(s, C.INVALID_OPERATION); },
    endTransformFeedback() { const s = S(this); if (!s.lost) synth(s, C.INVALID_OPERATION); },
    pauseTransformFeedback() { const s = S(this); if (!s.lost) synth(s, C.INVALID_OPERATION); },
    resumeTransformFeedback() { const s = S(this); if (!s.lost) synth(s, C.INVALID_OPERATION); },
    transformFeedbackVaryings() {},
    getTransformFeedbackVarying() { return null; },
  });
  function clearBuffer(cx, m, kind, buffer, drawbuffer, values, srcOffset) {
    const s = S(cx);
    if (s.lost) return;
    const v = seq(s, m, values, 3, srcOffset);
    if (!v) return;
    call(s, 'clearBuffer', E(buffer), Int(drawbuffer), kind, v, 0, 0);
  }

  // ---- extensions ---------------------------------------------------------------------------
  // What this implementation supports, in Chrome's order.
  function supported(s) {
    const list = s.webgl2 ? D.ext2 : D.ext1;
    return list.filter((e) => e !== 'EXT_float_blend' || s.blend32);
  }
  const extProtos = new Map();
  function extension(s, name) {
    const key = (s.webgl2 ? 'webgl2:' : 'webgl:') + name;
    let proto = extProtos.get(key);
    if (!proto) {
      const d = D.ext[key] || { tag: `[object ${name}]`, consts: {}, members: [] };
      proto = {};
      for (const [k, v] of Object.entries(d.consts)) Object.defineProperty(proto, k, { value: v, enumerable: true });
      const fns = EXT[name] || {};
      for (const [k, len] of d.members) {
        const fn = fns[k] || function () {};
        Object.defineProperty(fn, 'length', { value: Number(String(len).slice(1)) || 0 });
        Object.defineProperty(proto, k, { value: fn, writable: true, enumerable: true, configurable: true });
      }
      Object.defineProperty(proto, Symbol.toStringTag, { value: d.tag.slice(8, -1), configurable: true });
      extProtos.set(key, proto);
    }
    const e = Object.create(proto);
    st.set(e, s);
    return e;
  }
  const ES = (e) => {
    const s = st.get(e);
    if (!s) throw new TypeError('Illegal invocation');
    return s;
  };
  const EXT = {
    ANGLE_instanced_arrays: {
      drawArraysInstancedANGLE(mode, first, count, n) { const s = ES(this); if (!s.lost) call(s, 'drawArraysInstanced', E(mode), Int(first), Int(count), Int(n)); },
      drawElementsInstancedANGLE(mode, count, type, offset, n) { const s = ES(this); if (!s.lost) call(s, 'drawElementsInstanced', E(mode), Int(count), E(type), Long(offset), Int(n)); },
      vertexAttribDivisorANGLE(index, divisor) { const s = ES(this); if (!s.lost) call(s, 'vertexAttribDivisor', E(index), E(divisor)); },
    },
    OES_vertex_array_object: {
      createVertexArrayOES() { const s = ES(this); return s.lost ? null : wrap(s, 'vertexArray', call(s, 'createVertexArray')); },
      deleteVertexArrayOES(o) { const s = ES(this); if (s.lost) return; const id = oid(s, o, 'vertexArray', 'deleteVertexArrayOES', 1, true); if (id) call(s, 'deleteVertexArray', id); },
      isVertexArrayOES(o) { const s = ES(this); const i = info.get(o); return !s.lost && !!i && i.s === s && call(s, 'isVertexArray', i.id); },
      bindVertexArrayOES(o) { const s = ES(this); if (s.lost) return; const id = oid(s, o, 'vertexArray', 'bindVertexArrayOES', 1, true); if (id !== undefined) call(s, 'bindVertexArray', id); },
    },
    WEBGL_draw_buffers: {
      drawBuffersWEBGL(buffers) { const s = ES(this); if (!s.lost) call(s, 'drawBuffers', Array.from(buffers, E)); },
    },
    WEBGL_lose_context: {
      loseContext() { const s = ES(this); lose(s); },
      restoreContext() { const s = ES(this); restore(s); },
    },
  };

  // ---- context loss (WebGL §5.15.2) ---------------------------------------------------------
  function lose(s) {
    if (s.lost) { synth(s, C.INVALID_OPERATION); return; }
    s.lost = true;
    s.lostError = C.CONTEXT_LOST_WEBGL;
    H('gl', s.canvas, 'glDrop');
    addTimer(() => {
      const e = new WebGLContextEvent('webglcontextlost', { cancelable: true, statusMessage: '' });
      s.el.dispatchEvent(e);
      s.restorable = e.defaultPrevented;
    }, 0, [], false);
  }
  function restore(s) {
    if (!s.lost || !s.restorable) { if (!s.lost) synth(s, C.INVALID_OPERATION); return; }
    addTimer(() => {
      if (!newNative(s)) return;
      s.lost = false;
      s.objs.clear();
      for (const name of s.exts.keys()) call(s, 'enableExtension', name);
      s.el.dispatchEvent(new WebGLContextEvent('webglcontextrestored', { statusMessage: '' }));
    }, 0, [], false);
  }

  // ---- the interfaces -----------------------------------------------------------------------
  function buildProto(webgl2) {
    const proto = {};
    const kinds = new Map((webgl2 ? D.m2 : D.m1).filter(([k, kind]) => kind !== 'number' && k !== 'constructor'));
    // Members in Chrome's order: attributes, constants and operations interleaved.
    for (const k of webgl2 ? D.keys2 : D.keys1) {
      const kind = kinds.get(k);
      if (kind === undefined) {
        Object.defineProperty(proto, k, { value: C[k], enumerable: true });
        continue;
      }
      if (kind === 'get' || kind === 'getset') {
        const acc = ACC[k];
        Object.defineProperty(proto, k, { get: acc.get, set: kind === 'getset' ? acc.set : undefined, enumerable: true, configurable: true });
        continue;
      }
      const impl = M[k] || (webgl2 && M2[k]) || function () {};
      const len = Number(kind.slice(1));
      const fn = { [k]: function (...a) {
        if (a.length < len && REQUIRED[k] !== false) {
          const s = S(this);
          const need = REQUIRED[k] ?? len;
          if (a.length < need) throw new TypeError(`${fail(s, k)}: ${need} argument${need === 1 ? '' : 's'} required, but only ${a.length} present.`);
        }
        return impl.apply(this, a);
      } }[k];
      Object.defineProperty(fn, 'length', { value: len });
      Object.defineProperty(proto, k, { value: fn, writable: true, enumerable: true, configurable: true });
    }
    return proto;
  }
  // Methods whose optional trailing arguments lower the required count.
  const REQUIRED = { texImage2D: 6, texSubImage2D: 7, bufferData: 3, bufferSubData: 3, readPixels: 7, getExtension: 1 };
  const ACC = {
    canvas: { get() { return S(this).el; } },
    drawingBufferWidth: { get() { const s = S(this); return s.lost ? 0 : (H('gl', s.canvas, 'glSize') || [0, 0])[0]; } },
    drawingBufferHeight: { get() { const s = S(this); return s.lost ? 0 : (H('gl', s.canvas, 'glSize') || [0, 0])[1]; } },
    drawingBufferFormat: { get() { S(this); return C.RGBA8; } },
    drawingBufferColorSpace: { get() { return S(this).colorSpace; }, set(v) { const s = S(this); if (v === 'srgb' || v === 'display-p3') s.colorSpace = v; } },
    unpackColorSpace: { get() { return S(this).unpackColorSpace; }, set(v) { const s = S(this); if (v === 'srgb' || v === 'display-p3') s.unpackColorSpace = v; } },
  };
  const GL1 = iface('WebGLRenderingContext');
  const GL2 = iface('WebGL2RenderingContext');
  for (const [ctor, webgl2] of [[GL1, false], [GL2, true]]) {
    const proto = buildProto(webgl2);
    for (const k of Reflect.ownKeys(proto)) Object.defineProperty(ctor.prototype, k, Object.getOwnPropertyDescriptor(proto, k));
    const members = new Set((webgl2 ? D.m2 : D.m1).map((m) => m[0]));
    for (const k of webgl2 ? D.keys2 : D.keys1) if (!members.has(k)) Object.defineProperty(ctor, k, { value: C[k], enumerable: true });
  }

  // ---- creation -----------------------------------------------------------------------------
  function newNative(s) {
    const [w, h] = canvasSize(s.el);
    const a = s.attrs;
    return H('gl', s.canvas, 'glNew', s.webgl2, a.alpha, a.depth, a.stencil, a.antialias, a.premultipliedAlpha, a.preserveDrawingBuffer, w, h);
  }
  function create(canvas, type, attrs) {
    const webgl2 = type === 'webgl2';
    const o = attrs && typeof attrs === 'object' ? attrs : {};
    const b = (k, d) => o[k] === undefined ? d : !!o[k];
    const pp = o.powerPreference === undefined ? 'default' : String(o.powerPreference);
    if (!['default', 'low-power', 'high-performance'].includes(pp)) throw new TypeError(`Failed to execute 'getContext' on 'HTMLCanvasElement': The provided value '${pp}' is not a valid enum value of type WebGLPowerPreference.`);
    const s = {
      el: canvas, canvas: nid(canvas), webgl2, lost: false, lostError: 0, restorable: false, objs: new Map(), exts: new Map(),
      colorSpace: 'srgb', unpackColorSpace: 'srgb',
      attrs: {
        alpha: b('alpha', true), antialias: b('antialias', true), depth: b('depth', true), desynchronized: false,
        failIfMajorPerformanceCaveat: b('failIfMajorPerformanceCaveat', false), powerPreference: pp,
        premultipliedAlpha: b('premultipliedAlpha', true), preserveDrawingBuffer: b('preserveDrawingBuffer', false), stencil: b('stencil', false), xrCompatible: b('xrCompatible', false),
      },
    };
    if (!newNative(s)) {
      addTimer(() => canvas.dispatchEvent(new WebGLContextEvent('webglcontextcreationerror', { statusMessage: 'Could not create a WebGL context: no GPU adapter.' })), 0, [], false);
      return null;
    }
    s.blend32 = call(s, 'float32Blendable');
    registerSurface(canvas);
    const cx = Object.create((webgl2 ? GL2 : GL1).prototype);
    st.set(cx, s);
    return cx;
  }

  const globals = {
    WebGLRenderingContext: GL1, WebGL2RenderingContext: GL2, WebGLObject, WebGLBuffer: KINDS.buffer, WebGLFramebuffer: KINDS.framebuffer,
    WebGLProgram: KINDS.program, WebGLRenderbuffer: KINDS.renderbuffer, WebGLShader: KINDS.shader, WebGLTexture: KINDS.texture,
    WebGLUniformLocation, WebGLActiveInfo, WebGLShaderPrecisionFormat, WebGLVertexArrayObject: KINDS.vertexArray, WebGLQuery: KINDS.query,
    WebGLSampler: KINDS.sampler, WebGLSync: KINDS.sync, WebGLTransformFeedback: KINDS.transformFeedback, WebGLContextEvent,
  };
  return {
    globals,
    create,
    // The canvas's size changed: a new, cleared drawing buffer (WebGL §2.2).
    resized(canvas) {
      const [w, h] = canvasSize(canvas);
      H('gl', nid(canvas), 'glResize', w, h);
    },
  };
})
