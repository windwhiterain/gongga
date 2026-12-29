//! Turning a stored copy into the content part a request carries.
//!
//! See `docs/notes/server-multimodal.md`.
//!
//! # Invariant
//!
//! One answer per copy per request: `Files` memoises image and video uploads, so a
//! transcript naming the same file ten times uploads nothing twice and names it ten
//! times. Audio stays inline; video uses an uploaded file reference on Kimi and
//! MiniMax and inline bytes only on Chat Completions endpoints that take a data URL.

use std::collections::HashMap;

use serde_json::{Value, json};

use crate::llm::Face;
use crate::multimodal::{MediaRef, Modality, UploadKind, Uploaded, pictures, uploads};

/// What one request knows about the files behind its attachments.
#[derive(Clone)]
pub struct Files {
    store: crate::store::Store,
    uploader: std::sync::Arc<crate::llm::Uploader>,
    scope: String,
    /// Resolved this request: an image copy is asked about once, however often it is named.
    ///
    /// # Invariant
    ///
    /// Shared rather than copied, so the clone a pending future carries adds nothing
    /// to what the next row asks and everything to what it need not ask twice.
    resolved: std::sync::Arc<std::sync::Mutex<HashMap<i64, Option<String>>>>,
    /// Video file ids resolved this request, kept apart from image answers.
    ///
    /// # Invariant
    ///
    /// A failed upload is memoised as `None` too, so naming an unuploadable video in
    /// ten rows costs one attempt per request rather than ten uploads. Shared like
    /// `resolved`, never held across an `await`.
    video_resolved: std::sync::Arc<std::sync::Mutex<HashMap<i64, Option<String>>>>,
}

impl Files {
    pub fn new(store: crate::store::Store, uploader: std::sync::Arc<crate::llm::Uploader>) -> Self {
        Self {
            scope: uploader.scope(),
            store,
            uploader,
            resolved: std::sync::Arc::new(std::sync::Mutex::new(HashMap::new())),
            video_resolved: std::sync::Arc::new(std::sync::Mutex::new(HashMap::new())),
        }
    }

    /// The Responses content part for one attachment.
    ///
    /// # Invariant
    ///
    /// An image whose copy is still here is never dropped from a request: upload that
    /// fails degrades to the bytes inline. Audio uses `input_audio`; Responses has no
    /// video input part in the faces this build speaks, so video becomes an explicit
    /// sentence rather than a field no provider promised to read.
    pub async fn part(&mut self, media: &MediaRef) -> Value {
        match media.modality {
            Modality::Image => self.image_part(media).await,
            Modality::Audio => responses_audio(media),
            Modality::Video => note(
                media,
                Face::Responses,
                "the Responses API has no video input part",
            ),
        }
    }

    /// The Chat Completions content part for one attachment.
    pub async fn chat_part(&mut self, media: &MediaRef) -> Value {
        match media.modality {
            Modality::Image => chat_image(media),
            Modality::Audio => chat_audio(media),
            Modality::Video => self.chat_video(media).await,
        }
    }

    /// The Anthropic Messages content part for one attachment.
    ///
    /// # Invariant
    ///
    /// Images travel inline. Video is a `type="video"` block only on endpoints whose
    /// dialect accepts that block (MiniMax today); stock Anthropic and every other
    /// compatible endpoint get a sentence naming the file, and so does all audio.
    pub async fn base64_part(&mut self, media: &MediaRef) -> Value {
        match media.modality {
            Modality::Image => anthropic_image(media),
            Modality::Audio => note(
                media,
                Face::Anthropic,
                "the Anthropic Messages API has no audio input part",
            ),
            Modality::Video if self.uploader.anthropic_video() => self.anthropic_video(media).await,
            Modality::Video => note(
                media,
                Face::Anthropic,
                "the Anthropic Messages API has no video input part",
            ),
        }
    }

    /// One image on the Responses face, uploaded when the provider holds nothing usable.
    async fn image_part(&mut self, media: &MediaRef) -> Value {
        let Some(copy) = media.copy else {
            return inline_or_note(media, Face::Responses, pictures::read_missing(media));
        };
        let known = self
            .resolved
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&copy)
            .cloned();
        if let Some(known) = known {
            let known = &known;
            return match known {
                Some(id) => json!({"type": "input_image", "file_id": id, "detail": "auto"}),
                None => self.inline(media, copy),
            };
        }
        match self.mint(media, UploadKind::Image).await {
            Some(id) => {
                self.note(copy, Some(id.clone()));
                json!({"type": "input_image", "file_id": id, "detail": "auto"})
            }
            None => {
                self.note(copy, None);
                self.inline(media, copy)
            }
        }
    }

    /// The provider file id for a video copy, once per copy per request.
    ///
    /// # Invariant
    ///
    /// Only saved-copy ids enter the request cache: an attachment with no copy has no
    /// key that another row could share and is answered without touching the map.
    async fn video_file_id(&mut self, media: &MediaRef) -> Option<String> {
        let copy = media.copy?;
        let known = self
            .video_resolved
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&copy)
            .cloned();
        if let Some(known) = known {
            return known;
        }
        let minted = self.mint(media, UploadKind::Video).await;
        self.video_resolved
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(copy, minted.clone());
        minted
    }

    /// One video on the Chat Completions face: uploaded file reference or inline URL.
    ///
    /// # Invariant
    ///
    /// Endpoints without a video file dialect send the inline data URL their face
    /// defines. Kimi and MiniMax reference the uploaded id and get a `text` notice when
    /// no id can be had, never a data URL or a public URL their face would reject.
    ///
    /// # Invariant
    ///
    /// `video_url.fps` is written only on a dialect that documents it (`video_fps`)
    /// and only when `media.fps` is `Some`.
    async fn chat_video(&mut self, media: &MediaRef) -> Value {
        let Some(scheme) = self.uploader.video_scheme() else {
            return chat_video_inline(media);
        };
        match self.video_file_id(media).await {
            Some(id) => {
                let mut video_url = serde_json::Map::from_iter([(
                    "url".to_string(),
                    json!(format!("{scheme}://{id}")),
                )]);
                if self.uploader.video_fps()
                    && let Some(fps) = media.fps
                {
                    video_url.insert("fps".to_string(), json!(fps));
                }
                json!({
                    "type": "video_url",
                    "video_url": Value::Object(video_url),
                })
            }
            None => note(
                media,
                Face::ChatCompletions,
                "the video has no readable saved copy or the provider refused its upload",
            ),
        }
    }

    /// One video as MiniMax's Anthropic `type="video"` block.
    ///
    /// # Invariant
    ///
    /// Reached only when `Uploader::anthropic_video` admitted the endpoint, so a
    /// `type="video"` block never reaches stock Anthropic or an unverified face.
    /// `source.fps` is stated only when `media.fps` is `Some`; omitted, MiniMax's
    /// own default applies.
    async fn anthropic_video(&mut self, media: &MediaRef) -> Value {
        match self.video_file_id(media).await {
            Some(id) => {
                let mut source = serde_json::Map::from_iter([
                    ("type".to_string(), json!("url")),
                    ("url".to_string(), json!(format!("mm_file://{id}"))),
                    ("detail".to_string(), json!("default")),
                ]);
                if let Some(fps) = media.fps {
                    source.insert("fps".to_string(), json!(fps));
                }
                json!({
                    "type": "video",
                    "source": Value::Object(source),
                })
            }
            None => note(
                media,
                Face::Anthropic,
                "the video has no readable saved copy or the provider refused its upload",
            ),
        }
    }

    /// Records what this request decided about one image copy.
    fn note(&self, copy: i64, answer: Option<String>) {
        self.resolved
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(copy, answer);
    }

    /// The provider's file for `media`'s copy, reused while it has life left.
    ///
    /// # Invariant
    ///
    /// The bytes sent are read from the saved copy (`pictures::read(copy)`), never
    /// re-read from the path. A minted id is remembered in `uploads` under this
    /// endpoint's scope before it is returned, replacing any stale row.
    async fn mint(&self, media: &MediaRef, kind: UploadKind) -> Option<String> {
        let copy = media.copy?;
        let now = crate::store::now_millis();
        if let Ok(Some(upload)) = uploads::of(&self.store, &self.scope, copy)
            && upload.reusable_at(now)
        {
            return Some(upload.file_id);
        }
        let bytes = pictures::read(copy)?;
        let media_type = self.media_type(copy)?;
        let name = match kind {
            UploadKind::Image => format!("copy-{copy}"),
            UploadKind::Video => video_upload_name(media, copy),
        };
        let uploaded = match self.upload(&name, &media_type, &bytes, kind).await {
            Some(uploaded) => uploaded,
            None => return None,
        };
        if let Err(e) = uploads::remember(
            &self.store,
            &self.scope,
            copy,
            &uploaded.id,
            uploaded.expires_at,
        ) {
            tracing::warn!(copy, error = %e, "the file the provider minted cannot be recorded");
        }
        Some(uploaded.id)
    }

    /// One upload, with the account's quota given a chance to make room.
    ///
    /// # Invariant
    ///
    /// A quota refusal deletes this endpoint's oldest-expiring files and tries once
    /// more. Once, not in a loop: a second refusal is an account that is actually full,
    /// and deleting more of the user's files to find that out is not this function's
    /// business.
    async fn upload(
        &self,
        name: &str,
        media_type: &str,
        bytes: &[u8],
        kind: UploadKind,
    ) -> Option<Uploaded> {
        match self.uploader.upload(kind, name, media_type, bytes).await {
            Ok(uploaded) => Some(uploaded),
            Err(e) if is_quota(&e.to_string()) => {
                let freed = self.reclaim(100).await;
                tracing::warn!(
                    name,
                    freed,
                    "the account had no room for one more file; its oldest were deleted"
                );
                self.uploader
                    .upload(kind, name, media_type, bytes)
                    .await
                    .ok()
            }
            Err(e) => {
                tracing::warn!(name, error = %e, "no file id was minted for the upload");
                None
            }
        }
    }

    /// Deletes up to `limit` of this endpoint's files, oldest-expiring first, and
    /// forgets each one it deleted.
    async fn reclaim(&self, limit: usize) -> usize {
        let Ok(candidates) = uploads::oldest(&self.store, &self.scope, limit) else {
            return 0;
        };
        let mut freed = 0;
        for file_id in candidates {
            if self.uploader.delete(&file_id).await.is_ok() {
                let _ = uploads::forget(&self.store, &file_id);
                freed += 1;
            }
        }
        freed
    }

    /// The image bytes inline: what a request carries when no file can be named.
    fn inline(&self, media: &MediaRef, copy: i64) -> Value {
        match pictures::read(copy) {
            Some(bytes) => inline_image(media, &bytes),
            None => note(
                media,
                Face::Responses,
                "the saved copy is no longer readable",
            ),
        }
    }

    /// The media type an attachment copy was stored with.
    fn media_type(&self, copy: i64) -> Option<String> {
        self.store.picture_media_type(copy)
    }
}

/// Whether a provider's refusal is about room, not about the file.
fn is_quota(detail: &str) -> bool {
    let quota =
        detail.contains("quota") || detail.contains("storage") || detail.contains("too many files");
    quota && (detail.contains("429") || detail.contains("400") || detail.contains("403"))
}

/// The filename a video upload presents to a provider's Files API.
///
/// # Invariant
///
/// Keeps the source path's file extension when one exists, so a provider checking the
/// extension as well as the multipart MIME type sees the container it was given.
fn video_upload_name(media: &MediaRef, copy: i64) -> String {
    std::path::Path::new(&media.path)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| name.contains('.'))
        .map(str::to_string)
        .unwrap_or_else(|| format!("copy-{copy}"))
}

fn bytes(media: &MediaRef) -> Option<Vec<u8>> {
    media
        .copy
        .and_then(pictures::read)
        .or_else(|| pictures::read_missing(media))
}

fn inline_image(media: &MediaRef, bytes: &[u8]) -> Value {
    json!({
        "type": "input_image",
        "detail": "auto",
        "image_url": data_url(&media.media_type, bytes),
    })
}

fn chat_image(media: &MediaRef) -> Value {
    match bytes(media) {
        Some(bytes) => json!({
            "type": "image_url",
            "image_url": {"url": data_url(&media.media_type, &bytes)},
        }),
        None => note(
            media,
            Face::ChatCompletions,
            "the saved copy is no longer readable",
        ),
    }
}

fn anthropic_image(media: &MediaRef) -> Value {
    match bytes(media) {
        Some(bytes) => json!({
            "type": "image",
            "source": {
                "type": "base64",
                "media_type": media.media_type,
                "data": crate::base64::encode(&bytes),
            },
        }),
        None => note(
            media,
            Face::Anthropic,
            "the saved copy is no longer readable",
        ),
    }
}

fn responses_audio(media: &MediaRef) -> Value {
    let Some(format) = audio_format(&media.media_type) else {
        return note(
            media,
            Face::Responses,
            "the Responses audio part accepts WAV or MP3, and this file is neither",
        );
    };
    match bytes(media) {
        Some(bytes) => json!({
            "type": "input_audio",
            "input_audio": {
                "data": crate::base64::encode(&bytes),
                "format": format,
            },
        }),
        None => note(
            media,
            Face::Responses,
            "the saved copy is no longer readable",
        ),
    }
}

fn chat_audio(media: &MediaRef) -> Value {
    let Some(format) = audio_format(&media.media_type) else {
        return note(
            media,
            Face::ChatCompletions,
            "the Chat Completions audio part accepts WAV or MP3, and this file is neither",
        );
    };
    match bytes(media) {
        Some(bytes) => json!({
            "type": "input_audio",
            "input_audio": {
                "data": crate::base64::encode(&bytes),
                "format": format,
            },
        }),
        None => note(
            media,
            Face::ChatCompletions,
            "the saved copy is no longer readable",
        ),
    }
}

fn chat_video_inline(media: &MediaRef) -> Value {
    match bytes(media) {
        Some(bytes) => json!({
            "type": "video_url",
            "video_url": {"url": data_url(&media.media_type, &bytes)},
        }),
        None => note(
            media,
            Face::ChatCompletions,
            "the saved copy is no longer readable",
        ),
    }
}

fn audio_format(media_type: &str) -> Option<&'static str> {
    match media_type {
        "audio/wav" | "audio/x-wav" | "audio/wave" | "audio/vnd.wave" => Some("wav"),
        "audio/mpeg" | "audio/mp3" => Some("mp3"),
        _ => None,
    }
}

fn data_url(media_type: &str, bytes: &[u8]) -> String {
    format!("data:{media_type};base64,{}", crate::base64::encode(bytes))
}

fn note(media: &MediaRef, face: Face, reason: &str) -> Value {
    let kind = match face {
        Face::Responses => "input_text",
        Face::ChatCompletions | Face::Anthropic => "text",
    };
    json!({
        "type": kind,
        "text": format!("[the {} at {} cannot be sent: {reason}]", media.modality.as_str(), media.path),
    })
}

/// The part for an image row that recorded no copy: its path, or a note saying it is gone.
fn inline_or_note(media: &MediaRef, face: Face, bytes: Option<Vec<u8>>) -> Value {
    match bytes {
        Some(bytes) => inline_image(media, &bytes),
        None => note(media, face, "the saved copy is no longer readable"),
    }
}
