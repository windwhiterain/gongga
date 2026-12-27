//! The wire: XML is the result projection only; tool calls and the non-projected answer
//! are JSON.

mod call;
mod xml;
pub use call::NativeJson;
pub use xml::wire_text;

static CALL: NativeJson = NativeJson;

/// The call codec: JSON arguments (a provider hands tool calls as JSON).
///
/// # Invariant
///
/// Tool calls are JSON only: the provider converts the model's native format, so the
/// harness only repairs and parses JSON arguments, never a second wire.
pub fn call_codec() -> &'static NativeJson {
    &CALL
}
