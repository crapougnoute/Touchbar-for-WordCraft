# Touchbar for WordCraft

An **unofficial fork** of the open-source word processor [WordCraft](https://github.com/storytold/wordcraft), based on the official **0.19.1** source release. This modified desktop build adds support for Apple MacBook Pro models equipped with a Touch Bar. It is not built, distributed, or endorsed by the upstream WordCraft team or Apple.

## What this fork adds

- **Formatting controls:** use Bold, Italic, the text highlighter with its color picker, and the font-size buttons without leaving the document.
- **Word suggestions:** the collapsible strip shows the word you typed in quotes and up to two alternatives. Tap an alternative to replace the word, or tap the quoted word to keep it. At the beginning of a sentence or in an empty paragraph, the strip can offer up to three starters instead.
- **Suggestions in the document language:** the strip uses the proofing language at the caret, not the interface language. It uses WordCraft's dictionaries and, where available, the matching macOS spelling service to fill remaining slots. Common sentence starters in supported languages do not require a language-pack download. Unavailable suggestions leave slots blank; this is not general next-word prediction.
- **Typing responsiveness:** the official caret animation is kept. Suggestion lookup waits for a short pause and runs WordCraft's dictionary and document search in the background. Results for a previous caret position are discarded.

The Touch Bar controls are for the native macOS app on supported hardware. They are not available in the web build or CLI. The editor's regular spelling underline still uses WordCraft's proofing setup; the macOS fallback applies to Touch Bar suggestions only.

## Build and run on macOS

Use Rust 1.95 or newer and the macOS command-line developer tools. From this repository:

```sh
cargo run --release --locked -p wordcraft
```

Add `-- --sample` to open the sample document. In a blank document, click in the editing area to see sentence starters. To test French suggestions, set **Review → Language → Set Proofing Language** to French, type `bonjuor`, then pause. If the selected language has no available dictionary, see [Spelling dictionaries](docs/spelling-dictionaries.md). To check caret motion, make sure reduced motion is not active and `WORDCRAFT_CARET_GLIDE_MS` is not set to `0`.

Official installers do not include this fork's Touch Bar additions. The desktop fork disables the upstream updater so that an official installer cannot replace it. Rebuild this repository to update the fork.

## Upstream documentation and credits

- [Official WordCraft releases](https://github.com/storytold/wordcraft/releases), [architecture](docs/architecture.md), and [CLI/MCP](docs/mcp.md). The fork's MCP server requires explicit read and write roots and refuses `--connect`.
- WordCraft is dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option. Copyright (c) 2026 ArtCraft Team and the WordCraft contributors. Required notices are in [NOTICE](NOTICE); individual asset credits and licenses are in [ATTRIBUTION.md](ATTRIBUTION.md). Upstream marks are not covered by the code license; see [the separate brand notice](docs/brand/LICENSE-brand.txt).
