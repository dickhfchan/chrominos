# ADR-0079: Media files are fetched as they are needed

Status: accepted (2026-12-24)

## Context
A `<video>` or `<audio>` with a file source (FR-MEDIA-2, -3) fetched its
whole file before it showed a frame or told its duration, and a player
that was closed kept fetching to the end.

On a feed (Facebook's: about fifteen `<video preload="metadata">` per
screenful, megabytes each) over a slow link, the videos took the link.
Measured in a user's run: closing a reel returned to the feed, 14 video
files began to arrive, and 44 scripts the page then needed, most of them
a few kilobytes, each took over 15 seconds. The page looked as if the
click had not been taken. Fetching what plays first (2026-12-24) helped
the video the user started, not the page around the others.

Chrome fetches a media file by range as its buffer needs it: for a
player that does not play, the metadata and what shows the first frame;
for one that plays, some way ahead of the position, while it plays.

## Decision
* In a window, a player's file arrives into a buffer the demuxers read
  while the rest is on its way (`source::Buffer`). The request carries
  `Range: bytes=N-`, as Chrome's does.
* A player that does not play wants the first 256 KB (`HEAD`). Its tracks
  open as soon as the file's header parses, and its first frame is
  decoded from what is there. When that is not enough (a long file's
  header, a header at the end of the file, first pictures further in),
  it wants more, by doubling for the header and by `HEAD` for a frame.
* When what is wanted is here, the response is dropped, which closes its
  stream. `play()` asks for the rest from where it stopped, and from then
  on all of the file is fetched, through a later pause too.
* Playback does not wait for the end of the file: a sample that has not
  arrived makes the decoder wait, the clock stalls as it does when
  decoding is behind (`paused` stays false), and sound does the same.
* After a wait for data, and at the start, the clock runs only once
  three seconds past the position are here (or the whole file): a file
  that arrives slower than it plays otherwise showed a frame at a time as
  each arrived (seen 2026-12-24: "lagging at the start").
* A dropped player's fetch stops at its next chunk.
* The turns of 2026-12-24 stay: what plays never waits, the others go
  two at a time and not while a playing player is fetching.
* Outside a window (screenshots, tests, `file:` and `data:` sources) a
  file is fetched whole, as before.

Not done here, and where Chrome differs:
* The whole file is still held in memory once played (Chrome keeps a
  window of it).
* A seek past what has arrived waits for the fetch to reach it (Chrome
  asks for that range).
* A file whose header is at its end is fetched whole before it opens
  (Chrome asks for the end).
* These requests do not use the HTTP cache: a file played again is
  fetched again.

## Consequences
* A feed of videos costs each one's first 256 KB, not its whole file.
* The first frame and `loadedmetadata` come after 256 KB, not after the
  file; playback starts while the file arrives.
* `readyState` can fall back to 2 and the clock stall mid-play on a link
  slower than the video's bit rate, where before playback never stalled
  once it began (it began only when the file was complete).

## Verification
`a_player_fetches_the_start_and_the_rest_when_it_plays` (chrominos-media)
serves a file slowly by range: the player shows its first frame and
duration with part of the file, the server is cut off there, `play()`
asks from that offset and plays to the end with no error, and a closed
player's response is cut off. `the_clock_waits_while_the_file_buffers`
holds the clock while buffering without pausing.
