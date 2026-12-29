//! Multimodal attachments: formats, media types, and what a provider will accept.

pub(crate) mod files;
pub(crate) mod format;
pub(crate) mod pictures;
pub(crate) mod uploads;

/// The non-text kind a provider receives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Modality {
    Image,
    Video,
    Audio,
}

impl Modality {
    /// The roster's spelling for this modality.
    pub fn as_str(self) -> &'static str {
        match self {
            Modality::Image => "image",
            Modality::Video => "video",
            Modality::Audio => "audio",
        }
    }

    /// The modality a MIME type belongs to, never a file extension.
    pub fn of(media_type: &str) -> Option<Self> {
        let (kind, _) = media_type.split_once('/')?;
        match kind {
            "image" => Some(Modality::Image),
            "video" => Some(Modality::Video),
            "audio" => Some(Modality::Audio),
            _ => None,
        }
    }
}

/// The media type of a file, from what its bytes are.
///
/// # Invariant
///
/// The bytes decide, never the extension a file happens to carry. Images must be
/// structurally whole; audio and video are identified by their container signature.
pub use format::media_type;

/// What the provider answered when it took one attachment: the file, and when it goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Uploaded {
    pub id: String,
    /// When the provider stops serving it, in millis since the epoch.
    pub expires_at: i64,
}

/// Whether an upload backs an image reference or a video reference.
///
/// # Invariant
///
/// The kind, not the face, selects the upload's `purpose` and expiry fields: image
/// uploads use the face's default purpose and state `expires_after`, while video
/// uploads use the dialect's video purpose and never send `expires_after`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UploadKind {
    Image,
    Video,
}

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

/// Where an attachment is, and what it is.
#[derive(Debug, Clone, PartialEq)]
pub struct MediaRef {
    pub path: String,
    pub media_type: String,
    pub modality: Modality,
    /// The copy this home holds, named by the id the message appends.
    ///
    /// # Invariant
    ///
    /// The bytes shown to a model come from this copy, never from the path: a file
    /// the user has since overwritten is still the file that was sent.
    pub copy: Option<i64>,
    /// Video sampling fps stated by `@multimodal(..., fps = ...)`; `None` is the provider's default.
    ///
    /// # Invariant
    ///
    /// Only a video part carries `fps`; copies are still deduplicated by path and
    /// bytes alone, because `fps` chooses how a video is read, not which bytes it is.
    pub fps: Option<f64>,
}

impl MediaRef {
    /// A reference whose MIME type states its modality.
    pub fn new(path: impl Into<String>, media_type: impl Into<String>) -> Option<Self> {
        let media_type = media_type.into();
        Some(Self {
            modality: Modality::of(&media_type)?,
            path: path.into(),
            media_type,
            copy: None,
            fps: None,
        })
    }

    /// The pair a stored row keeps: a path, its type and modality, never the bytes.
    pub fn to_json(&self) -> Value {
        let mut row = json!({
            "path": self.path,
            "media_type": self.media_type,
            "modality": self.modality.as_str(),
        });
        if let Some(copy) = self.copy {
            row["copy"] = json!(copy);
        }
        if let Some(fps) = self.fps {
            row["fps"] = json!(fps);
        }
        row
    }

    /// Reads the current path, media type, modality and copy identity.
    ///
    /// # Invariant
    ///
    /// The migration adds `modality` to every older image row before this parser is
    /// used; there is no second, older row shape to guess at. `fps` is an optional
    /// member of this shape: absent is the provider default, never a malformed value.
    pub fn from_json(value: &Value) -> Option<Self> {
        let media_type = value.get("media_type")?.as_str()?.to_string();
        Some(Self {
            modality: match value.get("modality").and_then(|value| value.as_str())? {
                "image" => Modality::Image,
                "video" => Modality::Video,
                "audio" => Modality::Audio,
                _ => return None,
            },
            path: value.get("path")?.as_str()?.to_string(),
            media_type,
            copy: value.get("copy").and_then(serde_json::Value::as_i64),
            fps: value
                .get("fps")
                .and_then(serde_json::Value::as_f64)
                .filter(|fps| fps.is_finite() && *fps > 0.0),
        })
    }
}

/// `given` resolved against `cwd` when it is relative.
pub fn resolve(cwd: &Path, given: &str) -> PathBuf {
    let path = PathBuf::from(given);
    if path.is_absolute() || cwd.as_os_str().is_empty() {
        return path;
    }
    cwd.join(path)
}
