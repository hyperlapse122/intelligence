# Agent instructions

## Brand

Read [docs/brand-guidelines.md](docs/brand-guidelines.md) before you change
interface text, colors, type, icons, logos or product descriptions. It is the
source of truth. [docs/brand-book.html](docs/brand-book.html) shows the same
rules rendered.

- Take colors, font stacks, corner radii and spacing from
  [assets/design-tokens.css](assets/design-tokens.css) or
  [assets/design-tokens.json](assets/design-tokens.json), and logos and icons
  from [assets/logos](assets/logos).
- Write documentation in English. Keep interface labels, copy and examples of
  Korean style in Korean, with the English meaning beside them.
- Write Korean interface text in 해요체, and buttons and states as nouns. A
  document that must be in Korean uses 합니다체.
- When a brand rule changes, update the guidelines, the brand book, both token
  files and [DESIGN.md](DESIGN.md) together.
- The apps still carry the earlier look. Section 8 of the guidelines lists
  what to replace. Do not copy the old indigo or the orbit symbol into new work.

## Design

Read [DESIGN.md](DESIGN.md) before you design, build or review a screen. It
applies the brand to each platform. If it conflicts with the brand guidelines,
follow the guidelines and fix DESIGN.md.

- Read the shared sections, then your platform's section: Apple (SwiftUI),
  Android (Jetpack Compose), or Web, Windows and Linux.
- Build Apple and Android screens from native components and patterns. Do not
  port a layout from one platform to another.
- Support iPhone Duo on Apple, and foldables and desktop windows on Android.
  Keep the selection, draft and scroll position when the size changes.
- Use SF Symbols on Apple, Material Symbols on Android and Lucide elsewhere.
- After you edit DESIGN.md, run `npx @google/design.md lint DESIGN.md`.
