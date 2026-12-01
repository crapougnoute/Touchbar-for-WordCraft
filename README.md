# Touchbar for WordCraft

An **unofficial fork** of the open-source word processor [WordCraft](https://github.com/storytold/wordcraft), based on the official **0.19.1** source release. This modified desktop build adds support for Apple MacBook Pro models equipped with a Touch Bar. It is not built, distributed, or endorsed by the upstream WordCraft team or Apple.

## What this fork adds

The Touch Bar shows, from left to right:

| Control | What it does |
| --- | --- |
| **Bold / Italic / Underline** | Toggle buttons that follow the formatting at the caret. |
| **Highlighter** | Opens a scrolling row of highlight colours (No Color plus Word's fifteen). The button is tinted with the last highlight colour used. |
| **Font colour** | Opens a scrolling row of every text colour the ribbon offers: Automatic, the document theme's colours with their lighter and darker tints, then the ten standard colours. It works like the highlighter, but colours the letters themselves. The button is tinted with the last font colour used, which is shared with the ribbon. |
| **Font size block `A− 12 A+`** | One block. A− and A+ step the size down or up. The middle shows the size at the caret or selection (`–` when the selection mixes sizes). Tap it to pick a size from a scrolling list (the ribbon's list, 8 to 72). The current size is marked. |
| **Word suggestions** | A collapsible strip of three cells, on the right. |

### Word suggestions

- **While typing a word:** the first cell shows the word you typed in quotes, and the other two show corrections or completions. Tap an alternative to replace the word, or tap the quoted word to keep it.
- **At the start of a sentence** or in an empty paragraph: three common sentence starters.
- **Between words (new):** after a word and a space, the strip offers **next words to continue the sentence**. Words that followed the previous word in your own document come first, then common follow-up words for that word (for example, after French "Je": *suis*, *vais*, *pense*), then very frequent words of the language. Tap one to insert it with a space and get the next suggestions.
- **In the word's language:** suggestions always use the proofing language at the caret (**Review → Language → Set Proofing Language**), never the interface language. Built-in starters and next words cover French, English, Spanish, German, Italian, Portuguese and Dutch. Starters cover about fifty languages. Other languages rely on your document and the installed dictionary.
- Corrections use WordCraft's dictionaries and, where available, the macOS spelling service for that same language. Nothing is sent over the network.
- **No flicker while typing:** the words shown stay in place as you type and update when you pause. Until they update, taps on them do nothing, so an old suggestion can't replace the word you're typing.
- The strip hides while text is selected, so it never replaces a selection by mistake.

Every Touch Bar button runs one of WordCraft's registered commands, so automation can do the same things: `format.bold`, `format.italic`, `format.underline`, `format.highlight`, `format.color`, `format.size`, `format.shrinkFont`, `format.growFont`, `review.typingSuggestions` and `review.replaceWord` (`atSentenceStart: true` inserts a word at an empty caret).

### Responsiveness

The official caret animation is kept. Suggestions are looked up after a short pause in typing, on a background thread. Results for an older caret position are thrown away. The bar sends AppKit only what changed since the last frame.

The Touch Bar controls are for the native macOS app on supported hardware. They are not available in the web build or CLI.

## Download

Pre-built apps are on the [Releases](https://github.com/crapougnoute/Touchbar-for-WordCraft/releases) page. Each release has a universal DMG for Apple silicon and Intel Macs, plus the command-line tool as a zip.

The fork has no Apple Developer ID, so the app is **ad-hoc signed and not notarized**. The first time you open it, macOS blocks it. To open it anyway, right-click **WordCraft.app**, choose **Open**, then confirm, or allow it in **System Settings → Privacy & Security**.

## Build and run on macOS

Use Rust 1.95 or newer and the macOS command-line developer tools. You don't need administrator rights. From this repository:

```sh
cargo run --release --locked -p wordcraft
```

Add `-- --sample` to open the sample document. In a blank document, click in the editing area to see sentence starters, then tap one to see next-word suggestions. To test French suggestions, set **Review → Language → Set Proofing Language** to French, type `bonjuor`, then pause. If the selected language has no available dictionary, see [Spelling dictionaries](docs/spelling-dictionaries.md).

**Interface in French (or another language):** the translations come from [craft-i18n](https://github.com/storytold/craft-i18n) and are embedded when the app is built. Without them, the interface is English only. Fetch them at the pinned revision inside the project, then build with `CRAFT_I18N_DIR`:

```sh
git init -q target/craft-i18n && git -C target/craft-i18n fetch -q --depth 1 https://github.com/storytold/craft-i18n "$(cat craft-i18n.rev)" && git -C target/craft-i18n checkout -q FETCH_HEAD
CRAFT_I18N_DIR="$PWD/target/craft-i18n" cargo run --release --locked -p wordcraft
```

Then choose **File → Options → Language → Interface language → Français**. "Automatic" follows the macOS language. The same checkout also brings the spelling dictionaries and hyphenation for the Touch Bar suggestions. Release builds always include it.

To build the same DMG as a release (ad-hoc signed):

```sh
packaging/macos/package.sh --arch universal   # writes dist/release/*.dmg and *.zip
```

To run the checks for the Touch Bar code:

```sh
cargo fmt --all --check
cargo clippy -p wordcraft-touchbar -p wordcraft-ui-egui -p wordcraft-engine --all-targets -- -D warnings
cargo test -p wordcraft-touchbar
cargo test -p wordcraft-ui-egui touch_bar
cargo test -p wordcraft-engine typing
```

Official installers don't include this fork's Touch Bar additions. The fork turns off the upstream updater, so an official installer can't replace it. To update, download a new release or rebuild.

## Where the code is

- `crates/touchbar/src/model.rs`: what the bar shows (`State`) and reports (`Action`), with no AppKit code. It has unit tests.
- `crates/touchbar/src/mac.rs`: the AppKit `NSTouchBar`, with the popovers, the size block and the candidate strip. This is the only module that uses `unsafe`, and each block has a `// SAFETY:` comment.
- `crates/ui-egui/src/touch_bar.rs`: links the bar to the app. Each frame it reads the formatting at the caret, runs the commands for buttons that were pressed, and looks up suggestions in the background.
- `crates/engine/src/cmd/review/typing.rs`: the suggestion engine. It handles corrections, completions, sentence starters and next words. `typing/starters.rs` and `typing/next_words.rs` hold the built-in word lists.

## Releases (GitHub Actions)

`.github/workflows/touchbar-release.yml` does the following:

- On every push to `main` and every pull request: it checks formatting, runs Clippy and the Touch Bar and suggestion tests, and builds the app on a macOS runner.
- On a pushed tag `v*`, for example `v0.19.1-touchbar.2`: in a single macOS job (runners are scarce), it runs the tests, builds a universal `WordCraft.app`, packages the DMG and CLI zip, and publishes a GitHub release. The notes come from `docs/release-notes/<tag>.md`.

To make a release, write `docs/release-notes/<tag>.md`, commit it to `main`, then push the tag:

```sh
git tag v0.19.1-touchbar.2
git push origin v0.19.1-touchbar.2
```

## Known limits

- The new controls were written and tested without a physical Touch Bar. Their logic is covered by unit tests, but how they look on the bar has not been checked on hardware.
- Next words come from your document and short built-in lists. This is not a language model, so suggestions stay simple.

## Upstream documentation and credits

- [Official WordCraft releases](https://github.com/storytold/wordcraft/releases), [architecture](docs/architecture.md), and [CLI/MCP](docs/mcp.md). The fork's MCP server requires explicit read and write roots and refuses `--connect`.
- WordCraft is dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option. Copyright (c) 2026 ArtCraft Team and the WordCraft contributors. Required notices are in [NOTICE](NOTICE); individual asset credits and licenses are in [ATTRIBUTION.md](ATTRIBUTION.md). Upstream marks are not covered by the code license; see [the separate brand notice](docs/brand/LICENSE-brand.txt).
