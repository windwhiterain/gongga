# Channel aliases

- Add `ChannelSpec.alias`; expand aliases when config is read.
- Explicit channel rows beat aliases; empty, self, duplicate, and explicit-name conflicts refuse the config.
- `[channel.python] alias = ["python3"]` shares interactive Python framing.
- Bump ship protocol to 26 because protocol-25 builds reject the unknown `alias` field.
