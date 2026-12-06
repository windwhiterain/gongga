# Clipboard text is sanitized before the editor

The render-boundary sanitizer prevents escape residue on screen, but the canonical
draft still carried the original bytes until send. Move the clipboard boundary to
`clipboard::paste_text`: both Ctrl+V's clipboard read and bracketed paste now insert
only printable text, normalized newlines and tabs. The render-boundary sanitizer
stays for transcript data from other sources.

Verification: the real ConPTY harness pasted `ESC[13;28;13;1;0;1_` and
`ESC[13;28;13;0;0;1_`; the editor showed only `PASTE_CLEAN_ after`. Full build,
10 TUI tests, format, comments, layout, skill and ship gates pass.
