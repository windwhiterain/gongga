//! Turning a stored copy into the content part a request carries.
//!
//! See `docs/notes/server-multimodal.md`.
//!
//! # Invariant
//!
//! One answer per copy per request: `Files` memoises image uploads, so a transcript
//! naming the same picture ten times uploads nothing twice and names one file ten times.
//! Audio and video use the inline shape their provider face defines; an id is used only
//! where that face accepts one.

use std::collections::HashMap;

use serde_json::{Value, json};

use crate::llm::Face;
use crate::multimodal::{MediaRef, Modality, Uploaded, pictures, uploads};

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
}

impl Files {
    pub fn new(store: crate::store::Store, uploader: std::sync::Arc<crate::llm::Uploader>) -> Self {
        Self {
            scope: uploader.scope(),
            store,
            uploader,
            resolved: std::sync::Arc::new(std::sync::Mutex::new(HashMap::new())),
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
    pub fn chat_part(&self, media: &MediaRef) -> Value {
        match media.modality {
            Modality::Image => chat_image(media),
            Modality::Audio => chat_audio(media),
            Modality::Video => chat_video(media),
        }
    }

    /// The Anthropic Messages content part for one attachment.
    ///
    /// # Invariant
    ///
    /// Anthropic takes images inline. Audio and video have no part on this face, so
    /// they remain visible as a sentence naming the file instead of becoming malformed
    /// content or disappearing without explanation.
    pub fn base64_part(&self, media: &MediaRef) -> Value {
        match media.modality {
            Modality::Image => anthropic_image(media),
            Modality::Audio => note(
                media,
                Face::Anthropic,
                "the Anthropic Messages API has no audio input part",
            ),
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
        match self.mint(copy).await {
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

    /// Records what this request decided about one image copy.
    fn note(&self, copy: i64, answer: Option<String>) {
        self.resolved
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(copy, answer);
    }

    /// The provider's file for `copy`, reused when it has life left and minted when it
    /// does not.
    async fn mint(&self, copy: i64) -> Option<String> {
        let now = crate::store::now_millis();
        if let Ok(Some(upload)) = uploads::of(&self.store, &self.scope, copy)
            && upload.reusable_at(now)
        {
            return Some(upload.file_id);
        }
        // Not reusable: it expired, or there was never one. The old row is
        // replaced, so a stale id cannot come back.
        let bytes = pictures::read(copy)?;
        let media_type = self.media_type(copy)?;
        let uploaded = match self.upload(copy, &media_type, &bytes).await {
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
    async fn upload(&self, copy: i64, media_type: &str, bytes: &[u8]) -> Option<Uploaded> {
        let name = format!("copy-{copy}");
        match self.uploader.upload(&name, media_type, bytes).await {
            Ok(uploaded) => Some(uploaded),
            Err(e) if is_quota(&e.to_string()) => {
                let freed = self.reclaim(100).await;
                tracing::warn!(
                    copy,
                    freed,
                    "the account had no room for one more file; its oldest were deleted"
                );
                self.uploader.upload(&name, media_type, bytes).await.ok()
            }
            Err(e) => {
                tracing::warn!(copy, error = %e, "no file id was minted; the bytes go inline");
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

    /// The media type an image copy was stored with.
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

fn chat_video(media: &MediaRef) -> Value {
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
