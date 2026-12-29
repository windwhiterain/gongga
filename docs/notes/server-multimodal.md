# `crates/server/src/multimodal`

SPEC's `## Meta` asks for four things about an attachment a message names:

```
- `@multimodal(<path>)`, append id to it `@multimodal(<path>) (id)`.
  - copy the media file to the transcript, dedup by path.
```

`meta` appends the copy's id to the mention; `multimodal::files` resolves that copy
into the provider face's content part when a request is written; the bytes are kept
by `multimodal::pictures`.

## why a copy at all

A path is where an attachment came from, not what was sent. A conversation that names
`clip.mp4` six times is a conversation about six reads of that path, and the seventh
may be a different file. A transcript that pointed only at the path would silently
rewrite what the model saw, and a deleted file would leave a row with no way to send
it again.

The bytes are therefore copied once, under an id the row records. Equal bytes and MIME
type for the same path reuse the newest copy. Unequal bytes create a new row and copy;
an older message keeps the older bytes. The physical table and directory remain
`pictures` because their shape already stores arbitrary media and renaming them would
not add a capability.

## what an attachment is

The bytes decide, never the extension. `multimodal::media_type` keeps the structural
image checks: PNG chunks walk to `IEND` with `IHDR` first and an `IDAT`; JPEG states a
scan and closes with its end marker; GIF has its trailer; WebP's RIFF length and codec
chunk agree; BMP's stated length, pixel offset and header size are valid.

Audio and video use `infer`'s container signatures. That identifies the media class and
MIME type without trusting a suffix; it is not a full decode. The provider remains the
authority on whether it can decode the container. A signature-only stub is less likely
to poison a transcript than an extension-only guess, but a provider may still refuse a
malformed media file.

A mention whose bytes are not supported media stays text. The row keeps the reference,
gets no copy id, and a request carries it as prose. This is true both for a user message
(`meta::attachment`) and for a tool result (`Agent::attach_references`).

## model capability and provider projection

The roster's `modalities` is the capability boundary. `None` means the roster states no
opinion and admits the attachment; an explicit list without the detected modality
refuses it before copying. `Capabilities` is fixed when the turn starts, so every tool
call in that turn makes the same decision.

`multimodal::files` owns the projection table:

| Face | Image | Audio | Video |
| --- | --- | --- | --- |
| Responses | `input_image`, file id or inline | `input_audio` for WAV or MP3 | text notice (no Responses face here takes video, including Kimi's) |
| Chat Completions | `image_url` | `input_audio` for WAV or MP3 | `video_url` with `ms://<file-id>` on Kimi, `mm_file://<file_id>` on MiniMax, inline `data:` URL elsewhere; text notice on Kimi/MiniMax if no id can be had |
| Anthropic Messages | `image` base64 | text notice | `type="video"` with `source.url = mm_file://<file_id>` on MiniMax; text notice on every other endpoint |

A text notice is not a compatibility fallback. It is the explicit representation of a
modality the selected API face (or this endpoint's provider) has no content part for.
Sending an invented field would turn a knowable limitation into an opaque provider refusal.

Video's reference depends on the provider even when `Face` is the same. `Uploader`
classifies the connection into an upload dialect from the endpoint host and the roster
route id together, never from `Face` alone:

- **Kimi**: host under `kimi.com`, `kimi.ai`, `moonshot.cn`, `moonshot.ai`, or route
  `kimi-coding`.
- **MiniMax**: host under `minimax.cn`, `minimaxi.com`, `minimax.io`, or route
  `minimax-cn` / `minimax-cn-plan`.
- **Generic**: everything else. Generic Chat Completions keeps its inline `video_url`
  data URL (for faces that accept one); generic Anthropic Messages gets the text notice.

Stock Anthropic Messages has no `video` block, and Kimi's Anthropic face is not given
one either: `type="video"` is emitted only when `Uploader::anthropic_video` admits a
MiniMax endpoint. Model-level admission is still the roster's `modalities` gate above,
which refuses video before copying for models that list no video (such as `DeepSeek-Flash`).

## where the copy lives

`<home>/pictures/<id>`, beside the database rather than in it. The file has no extension;
the MIME type is in the row. `install` is called by `Store::open`. Without a home
(`:memory:`), the row keeps its path and inline projections read that path as the last
resort; uploaded video references read only the saved copy file, so a missing copy
becomes a text notice rather than bytes re-read from a path that may have changed.

The copy is written whole to a temporary file and renamed into place. The row is written
first and dropped if the file write fails. A crash can therefore leave a row with no
file, but never a half file that a request mistakes for complete media.

## uploads are request-local answers

A row records the home's copy id, never the provider's file id. `uploads` holds
`(scope, copy) -> (file_id, expires_at)` for image uploads on the Responses face and
video uploads on Kimi and MiniMax (on Chat Completions, and for MiniMax also Anthropic
Messages). The scope is the connection's `base_url`, never the key, because provider
accounts may share files across keys while two endpoints do not. Note that MiniMax's
Anthropic scope (`https://api.minimax.cn/anthropic`) and Chat scope
(`https://api.minimax.cn/v1`) are therefore distinct rows even though the underlying
MiniMax account holds both files.

`Files` is per request and memoises image and video resolution in separate shared maps,
so one copy named ten times is uploaded once. Video `None` answers (copy missing or
upload refused) are memoised too, so ten rows naming an unuploadable video make one
attempt per request rather than ten. A provider file is reused only while it has enough
life left for the request (one-hour margin); otherwise it is replaced. A quota refusal
deletes this endpoint's oldest-expiring files and retries once, never in a loop.

Upload parameters depend on `UploadKind` and dialect, not just `Face`:

- **Images (Responses, existing path)**: `POST {base_url}/files` with
  `purpose="user_data"` and `expires_after[anchor]=created_at`,
  `expires_after[seconds]=604800`. On failure or second refusal an image falls back to
  inline bytes on Responses, as before.
- **Kimi video**: `POST {base_url}/files` with `purpose="video"` and **no** `expires_after`.
  The multipart filename keeps the source path's extension. The answer's top-level `id`
  is the file id; `extract_status == "error"` is treated as an upload failure. The Chat
  part is `{"type":"video_url","video_url":{"url":"ms://<id>"}}` — `ms` is moonshot
  storage. Kimi's vision guide states video references use `ms://<file-id>` via Files
  upload, not public URLs, and very large videos must be uploaded because of request
  body limits. Upload limit is 100 MiB per file; documented video MIME types are
  `video/mp4`, `video/mpeg`, `video/mov`, `video/avi`, `video/x-flv`, `video/mpg`,
  `video/webm`, `video/wmv`, `video/3gpp`, and combined video duration per request is at
  most 500 s. Sources: <https://platform.kimi.ai/docs/guide/use-kimi-vision-model> and
  <https://platform.kimi.ai/docs/api/files-upload> (checked 2026-12-27).
- **MiniMax video**: `POST {origin}/v1/files/upload` with
  `purpose="video_understanding"` and no `expires_after`. For an Anthropic connection
  whose `base_url` ends in `/anthropic`, the upload URL strips that suffix and appends
  `/v1/files/upload` — MiniMax serves its Files API on `{origin}/v1`, not under
  `/anthropic`. Response is `{file: {file_id, created_at, ...}, base_resp: {status_code, status_msg}}`:
  HTTP 200 with `base_resp.status_code != 0` is a refusal, and `file.file_id` may be a
  JSON string or integer. Integer ids are converted to decimal text with `as_u64` /
  `as_i64`, never `f64` (MiniMax ids exceed 2^53 and lose digits through floats).
  `video_understanding` files are retained up to 7 days; when the response states no
  `expires_at`, `uploads` records the local 7-day assumption (`expiry_assumed`), and the
  one-hour reuse margin keeps it inside the stated window.

  - On Anthropic Messages the part is
    `{"type":"video","source":{"type":"url","url":"mm_file://<file_id>","detail":"default"}}`
    plus `"fps": <f>` inside `source` when the attachment stated `fps`.
    `detail` accepts `low`/`default`/`high` (default `default`); an omitted `fps` is
    not sent, so the provider default (2, allowed 0.2–5) applies.
  - On Chat Completions it is `{"type":"video_url","video_url":{"url":"mm_file://<file_id>"}}`
    plus `"fps": <f>` inside `video_url` when the attachment stated `fps`.
  - Provider limits from MiniMax's docs: containers MP4, AVI, MOV, MKV; inline URL or
    base64 video ≤50 MB (request body ≤128 MB), `mm_file://` video ≤512 MB; at most 20
    videos per request; duration ≤30 minutes. Sources:
    <https://platform.minimax.cn/docs/api-reference/text-anthropic-api>,
    <https://platform.minimax.cn/docs/api-reference/text-openai-api>,
    <https://platform.minimax.cn/docs/api-reference/file-management-upload> (checked 2026-12-27).

When a Kimi or MiniMax video copy cannot be read or its upload is refused (including a
second refusal after quota reclaim), the request carries a `text` notice naming the
path and reason — never a data URL or public URL the provider did not promise. `Uploader::delete`
still uses OpenAI's `DELETE {base_url}/files/{id}`; MiniMax documents deletion as
`POST /v1/files/delete` with specific purposes, so a failed reclaim delete on MiniMax
simply frees nothing and still retries the upload at most once.

Audio uses the inline parts their selected faces define. OpenAI's audio part takes
base64 WAV or MP3 and is not given a file id its wire shape does not accept.

## video `fps`: attachment state, provider-scoped projection

`MediaRef` carries `fps: Option<f64>` beside `copy` (an optional key in the row's
`attachments` JSON; absent means `None`, so no database migrator or schema bump is
involved). Two mentions of one video at different `fps` share one byte copy (`copy`
id and `pictures` dedup unchanged) and each record its own `fps` in its row's
attachment list.

`fps` reaches a request part only through `Uploader::video_fps()` (MiniMax dialect
only) or `anthropic_video` (already MiniMax-only): `source.fps` on Anthropic and
`video_url.fps` on MiniMax Chat Completions. Kimi's `ms://` parts, generic inline
`data:` `video_url` parts and Responses never carry `fps` — a field a provider did
not document is never invented for it. The harness does not clamp `fps` to MiniMax's
`0.2–5`: parsing admits any finite positive float and MiniMax refuses out-of-range
values itself (the provider is the authority on its parameter domain).

## stored shape and migration

Version 23 renames the JSON member `images` to `attachments` and adds `modality` to each
entry. `22-to-23.py` rewrites both `messages.display` and `pending_tasks.payload` in one
transaction. Old rows contain only images, but the migrator derives the modality from
the recorded MIME type rather than assuming it. The runtime parser accepts only the new
shape; there is no old-row fallback.

The content protocol moves from 39 to 40 because `modality_refusal` replaces the required
`image_refusal` template. An older build must keep the last content whose required prompt
and stored attachment shape it understands.
