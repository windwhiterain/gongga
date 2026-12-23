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
| Responses | `input_image`, file id or inline | `input_audio` for WAV or MP3 | text notice |
| Chat Completions | `image_url` | `input_audio` for WAV or MP3 | `video_url` |
| Anthropic Messages | `image` base64 | text notice | text notice |

A text notice is not a compatibility fallback. It is the explicit representation of a
modality the selected API face has no content part for. Sending an invented field would
turn a knowable limitation into an opaque provider refusal.

## where the copy lives

`<home>/pictures/<id>`, beside the database rather than in it. The file has no extension;
the MIME type is in the row. `install` is called by `Store::open`. Without a home
(`:memory:`), the row keeps its path and `files` reads that path as the last resort.

The copy is written whole to a temporary file and renamed into place. The row is written
first and dropped if the file write fails. A crash can therefore leave a row with no
file, but never a half file that a request mistakes for complete media.

## uploads are request-local answers

A row records the home's copy id, never the provider's file id. `uploads` holds
`(scope, copy) -> (file_id, expires_at)` for image uploads on the Responses face. The
scope is the endpoint, never the key, because provider accounts may share files across
keys while two endpoints do not.

`Files` is per request and memoises image resolution, so one copy named ten times is
uploaded once. A provider file is reused only while it has enough life left for the
request; otherwise it is replaced. A quota refusal deletes this endpoint's
oldest-expiring files and retries once. A second refusal falls back to inline bytes
rather than looping over the user's files.

Audio and video use the inline parts their selected faces define. OpenAI's audio part
takes base64 WAV or MP3, and Chat Completions' video part takes a URL, so neither is
given a file id its wire shape does not accept.

## stored shape and migration

Version 23 renames the JSON member `images` to `attachments` and adds `modality` to each
entry. `22-to-23.py` rewrites both `messages.display` and `pending_tasks.payload` in one
transaction. Old rows contain only images, but the migrator derives the modality from
the recorded MIME type rather than assuming it. The runtime parser accepts only the new
shape; there is no old-row fallback.

The content protocol moves from 39 to 40 because `modality_refusal` replaces the required
`image_refusal` template. An older build must keep the last content whose required prompt
and stored attachment shape it understands.
