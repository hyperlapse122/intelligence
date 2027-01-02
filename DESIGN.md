---
version: alpha
name: Intelligence
description: A second brain and agent harness for people and teams. Apple uses native SwiftUI, Android uses native Jetpack Compose, and Web, Windows and Linux use the brand tokens directly.
colors:
  primary: "{colors.action}"
  background: "#FFFFFF"
  surface: "#F3F4F2"
  text: "#16181D"
  text-muted: "#585D67"
  action: "#1049C9"
  action-hover: "#0B379B"
  on-action: "#FFFFFF"
  evidence: "#ECF24E"
  on-evidence: "#16181D"
  control: "#858A94"
  rule: "#D9DBD6"
  success: "#1B7040"
  warning: "#9A4B00"
  error: "#B9232B"
typography:
  display:
    fontFamily: Pretendard, Noto Sans KR, Noto Sans CJK KR, sans-serif
    fontSize: 40px
    fontWeight: 700
    lineHeight: 1.2
  display-small-screen:
    fontFamily: Pretendard, Noto Sans KR, Noto Sans CJK KR, sans-serif
    fontSize: 32px
    fontWeight: 700
    lineHeight: 1.2
  screen-title:
    fontFamily: Pretendard, Noto Sans KR, Noto Sans CJK KR, sans-serif
    fontSize: 24px
    fontWeight: 700
    lineHeight: 1.35
  section-title:
    fontFamily: Pretendard, Noto Sans KR, Noto Sans CJK KR, sans-serif
    fontSize: 18px
    fontWeight: 600
    lineHeight: 1.45
  body:
    fontFamily: Pretendard, Noto Sans KR, Noto Sans CJK KR, sans-serif
    fontSize: 16px
    fontWeight: 400
    lineHeight: 1.65
  body-dense:
    fontFamily: Pretendard, Noto Sans KR, Noto Sans CJK KR, sans-serif
    fontSize: 15px
    fontWeight: 400
    lineHeight: 1.6
  caption:
    fontFamily: Pretendard, Noto Sans KR, Noto Sans CJK KR, sans-serif
    fontSize: 13px
    fontWeight: 400
    lineHeight: 1.5
  quote:
    fontFamily: Noto Serif KR, Noto Serif CJK KR, AppleMyungjo, serif
    fontSize: 16px
    fontWeight: 400
    lineHeight: 1.75
  mono:
    fontFamily: ui-monospace, Cascadia Code, Noto Sans Mono, monospace
rounded:
  control: 8px
  card: 12px
  dialog: 16px
spacing:
  within: 8px
  controls: 12px
  card: 24px
  group: 32px
  control-height: 40px
motion:
  evidence:
    duration: 180ms
---

# Intelligence

## Overview

Intelligence answers from evidence in the records of people and teams. It makes an outbound change only after someone approves it. The colors come from paper documents. Black is the printed source, lemon is evidence marked with a highlighter, and blue is a decision someone wrote in pen.

The design has two layers. Where the brand and a platform conflict below, follow this split.

- **The brand decides:** what each color means, the quote typeface, how evidence and approval appear, the writing style and the logo. These are the same on every platform.
- **The platform decides:** navigation, controls, icons, body typefaces and sizes, spacing, corners, depth, screen transitions and gestures. Apple follows the Human Interface Guidelines and SwiftUI. Android follows Material 3 and Jetpack Compose.

Do not make the Apple and Android screens match each other, and do not redraw a Web screen on either. Build the same task from each platform's standard components.

| Target | Built with | Tokens used from this document |
| --- | --- | --- |
| iOS (including iPhone Duo), iPadOS, macOS | SwiftUI | Colors, the typeface, weight and line height of `quote`, `motion` |
| Android phones, tablets, foldables and desktop windows | Jetpack Compose, Material 3 | Colors, the typeface, weight and line height of `quote`, `motion` |
| Web, Windows, Linux | Brand tokens | All |

`@docs/brand-guidelines.md` is the source of truth for the brand. The values are also in `@assets/design-tokens.css` and `@assets/design-tokens.json`.

## Colors

- Use `action` where a person chooses or decides: primary actions, links, focus and selection. Do not use it to mark text that AI wrote.
- `primary` is an alias of `action`. Use `action` in new code. In the dark theme, `primary` also follows the value of `action`.
- Use `evidence` only behind the sentence that supports an answer. Text on it is always `on-evidence`, with quotation marks or a source link beside it.
- Use `success` for a result confirmed as complete, `warning` for a state that needs checking, and `error` for failures and irreversible actions. Pair each with text or an icon.
- Use `control` for the borders of inputs and controls, and `rule` only for decorative dividers.
- There is no color for AI. Tell apps apart by name and symbol, and do not give an app its own color.
- Check every new color pair against WCAG 2.2 AA contrast in both the light and dark themes.

## Themes

The YAML above holds the light theme. The dark theme uses the values below and does not invert the light colors. Every platform follows the system theme setting.

| Token | Dark theme |
| --- | --- |
| `background` | #16181D |
| `surface` | #20232A |
| `text` | #F1F2EF |
| `text-muted` | #A9AEB8 |
| `action` | #8DB0FF |
| `action-hover` | #B3CAFF |
| `on-action` | #16181D |
| `evidence` | #45480F |
| `on-evidence` | #F5F8A8 |
| `control` | #737986 |
| `rule` | #343841 |
| `success` | #7BD39A |
| `warning` | #FFB36B |
| `error` | #FF9A9A |

## Typography

The typeface shows who is speaking. Set the product's own words in sans serif, and words taken verbatim from a source in `quote`.

- Use `quote` only for a passage copied word for word. Set summaries and translations in the body typeface. Match the size of the surrounding body text and do not italicize.
- Do not rely on the typeface alone to mark a quote. Add quotation marks and a source link.
- Use `mono` only where characters must be compared exactly, such as code, logs, IDs and hashes. Code and logs stay monospaced when quoted.
- On Apple and Android, use the platform's text styles for body text and headings, and do not bundle a typeface for them. The YAML size scale applies only to Web, Windows and Linux.
- Ship Noto Serif KR on every platform. On Apple and Android, include only the weight that `quote` uses.

## Layout

`spacing` applies only to Web, Windows and Linux. Apple and Android use the spacing of their system components and platform guidelines.

- Separate elements within one group, such as a title and its description or an icon and its label, with `within`.
- Separate adjacent buttons or inputs with `controls`.
- Use `card` for the padding inside cards and dialogs, and `group` between separate groups.
- Separate groups with space first. Add a divider only when space does not make the grouping clear.

## Shapes

`rounded` applies only to Web, Windows and Linux. Apple and Android keep the shapes of their system components.

- Use `control` for buttons, inputs and the selected menu item, `card` for cards, and `dialog` for dialogs.
- Do not give an inner element rounder corners than the element around it.

## Motion

- When evidence appears, the `evidence` color may sweep across it once in the reading direction. Finish within the duration of `motion.evidence`.
- When the reduce motion setting is on, show the result at once with no movement.
- On Apple and Android, keep the system defaults for screen transitions, sheets and controls.
- Draw an icon on or off only when it adds to the icon's meaning, such as progress, completion or direction. Play it once when the state changes. Do not loop it for decoration or run it on several icons at once. The platform sections say how to build it.
- Draw a completion icon only after the result is confirmed, not right after approval or while the change waits to be sent.

## Iconography

| Target | Icons |
| --- | --- |
| Apple | SF Symbols |
| Android | Material Symbols |
| Web, Windows, Linux | Lucide |

- Do not mix icon sets on one platform. Draw an icon only when the set lacks it, and use the brand grid. The grid and stroke width are in `@docs/brand-guidelines.md`.
- For the same action, choose the symbol that is familiar on each platform. Do not copy a drawing from another set to make the platforms match.
- Give an icon-only button an accessible name. Treat an icon as decorative when text beside it says the same thing.
- Do not use `sparkles` in SF Symbols or Lucide, or `auto_awesome` in Material Symbols, to represent AI.

## Voice & Content Strategy

The interface is in Korean. These rules cover Korean text, and the examples stay in Korean.

- Write screens, notifications, errors and help in 해요체, the polite informal style. Write buttons, menus, status badges and table headings as nouns. A button says `승인` (approval), not `승인하기` (to approve).
- State the result first. If needed, add the next step in one sentence.
- Use different words for proposed (제안), approved (승인), sent (전송) and complete (완료). Do not call a change complete when it is approved but not yet sent.
- If the delivery result is unknown, say so. Tell the person where to check before you suggest trying again.
- Use the fixed terms 작업 공간 (workspace), 근거 (evidence), 제안 (proposal), 승인 (approval) and 목표 (goal). Use an app's full name: `Intelligence Orbit`, not `Orbit`.
- Follow each platform's standard terms and button order, in the writing style above.

`@docs/brand-guidelines.md` has sentences for common situations and the phrases to avoid.

## Components

These three product rules hold on every platform. Build their appearance from each platform's standard components.

### Evidence and quotes

- Let people go straight from an answer to the matching passage in the source.
- Give a quote the `quote` typeface, quotation marks and a source link. Put the `evidence` background behind the supporting sentence.
- If there is no evidence, say that the answer was withheld and suggest asking with a different name or date.
- If pieces of evidence disagree, show them together instead of picking one.

### Approval

- Before an outbound change runs, show its content and ask for approval. Run exactly what was shown.
- Fill the approve button with `action`.
- After approval, distinguish waiting to send, complete and unconfirmed.
- Mark an irreversible action with the platform's destructive style and the `error` color, and say in a sentence that it cannot be undone.

### Workspace

- Always show in text whether the person is in their personal space or a team space.

## Platforms

### Apple: SwiftUI

**Structure**

- For several top-level screens, use `TabView` on iPhone, tabs that adapt to a sidebar or `NavigationSplitView` on iPad, and the sidebar of `NavigationSplitView` on macOS. Tabs only navigate. Do not put actions in them.
- Use `NavigationStack` for hierarchy, `toolbar` for screen actions and `searchable` for search. Do not block the edge swipe that goes back.
- Change the layout by size class and actual width, not by device type. Respect the safe areas and the keyboard area.
- When the window resizes or the device folds, keep the selected item, the draft, the scroll position and the focus.
- Do not stretch the iPad screen to make the macOS one. Offer the main actions in the menu bar and as keyboard shortcuts too, put settings in the `Settings` scene, and support window resizing and keyboard control.

**iPhone Duo**

- Keep the structure and controls of iPhone and change only the arrangement to fit the size. Treat the outer display as compact width and the inner display as regular width. Do not branch on a display name or a fixed width.
- Offer the same features and state on both displays. Do not create a feature that works only when the device is open.
- Build list and detail with `NavigationSplitView`, which shows both on the inner display and one at a time on the outer display. Build two views that belong side by side, such as an answer and its source, with `ArrangementView` inside the navigation container.
- Leave the position of toolbars and tab bars to the system. The system may place a bar vertically along a side, so build each toolbar item as a `Label` with a title and a symbol, and avoid text-only buttons and fixed spacing.
- Use `ToolbarItemVisibilityPriority` to choose which actions stay when space runs out. Keep deciding actions such as approve, and move the rest to `ToolbarOverflowMenu`.
- Do not put text or controls over the fold or the camera area. In a custom layout, follow `ReservedRegion`, and do not assume the left and right safe areas are equal. Give grids an even number of columns.
- In Xcode's Device Hub, check the outer and inner displays, both orientations, folding and unfolding while in use, and Split View.

**Color and materials**

- Register the role colors as Color Sets with light and dark appearances, and set `action` as the app's accent color.
- Use role colors in content you draw yourself. Leave the backgrounds, text and dividers of system components to the system semantic colors.
- Leave Liquid Glass to the system components that float above content: tab bars, toolbars, sidebars and sheets. Do not use it on answers, quotes, list rows or cards.
- Do not paint an opaque background behind a bar. Apply the accent color only to the screen's primary action and to selection.
- Check that everything stays readable with Reduce Transparency and Increase Contrast turned on.

**Text and icons**

- Use text styles such as `.body` and `.headline`. Make quotes scale with Dynamic Type through `Font.custom(_:size:relativeTo:)`.
- Match the weight and size of an SF Symbol to the text style beside it.
- Draw icons on and off with `.drawOn` and `.drawOff` of `symbolEffect`. Branch with `#available` and show a static symbol on systems without the effect.
- When `accessibilityReduceMotion` is on, show the final symbol without the effect.

**Interaction**

- Use `sheet` for a focused task, `confirmationDialog` or `alert` to confirm an irreversible action, and `ContentUnavailableView` for an empty screen.
- Build lists with `List`, input and settings with `Form`, and actions with `Button`, so VoiceOver and keyboard behavior keep working. Set `role: .destructive` on destructive actions.
- Do not create an action that only a swipe or a long press can reach. Offer it as a button or in a menu too.
- Keep the default touch target size from the Human Interface Guidelines.

### Android: Jetpack Compose

**Structure**

- Build top-level navigation with `NavigationSuiteScaffold`. It becomes a navigation bar in a narrow window and a navigation rail in a wide one.
- Put at most five destinations in the navigation bar. Move the rest inside a parent screen.
- Compose a screen from `Scaffold` and a top app bar. Where the width fits both list and detail, use the list-detail pane layout. Branch on the window size class, not the device type.
- Draw edge to edge and apply the insets of the system bars, display cutout and keyboard. Do not block system back or predictive back.

**Foldables**

- Use one column and a navigation bar when folded, and two panes and a navigation rail when open. When the device opens, keep the content that was on the folded screen and add supporting content such as a list or the source.
- Read the fold state from `FoldingFeature` in WindowManager. Do not put text, controls, dialogs or menus over the fold. When the fold splits the screen, align the boundary between panes with it.
- When the device is half open, change only the screens that work better split. In tabletop posture, with a horizontal fold, put what people watch on top and the controls below. In book posture, with a vertical fold, put the source and the answer side by side.
- Restore the selected item, the draft, the scroll position and the navigation history even if folding recreates the screen.
- Check devices with a 1:1 inner screen and with a 4:3 inner screen.

**Desktop windows**

- Let people resize the window freely. Do not lock the orientation or the aspect ratio.
- When the top app bar merges with the window's caption bar, apply `WindowInsets.captionBar` and keep the system button area clear. Make the caption buttons visible in both the light and dark themes.
- The layout may be denser for mouse and touchpad use. Check the input device, not only the window width.
- Support keyboard navigation, shortcuts, hover states and right-click menus. Do not create an action that only these can reach.
- Let screens for comparing documents or answers open in a new window, and support drag and drop between windows.

**Color**

Map the role colors to the `ColorScheme` of `MaterialTheme`, and read them in components through `MaterialTheme.colorScheme`.

| Brand token | `ColorScheme` role |
| --- | --- |
| `background` | `background`, `surface`, `onError` |
| `surface` | The `surfaceContainer` family, `surfaceVariant` |
| `text` | `onBackground`, `onSurface` |
| `text-muted` | `onSurfaceVariant` |
| `action` | `primary` |
| `on-action` | `onPrimary` |
| `control` | `outline` |
| `rule` | `outlineVariant` |
| `error` | `error` |

- Set every role the table omits too, using `action` and the neutral colors. An unset role shows the purple of Material's baseline palette.
- Keep `evidence`, `on-evidence`, `success` and `warning` out of `ColorScheme`. Provide them as extended colors through a `CompositionLocal`. Mapping lemon to `tertiary` would spread it to components that are not evidence.
- Do not use dynamic color, which takes colors from the wallpaper. Blue and lemon must mean the same thing on every device.
- Leave the pressed state to Material's state layer and ripple. Do not switch to `action-hover`.

**Text and icons**

- Use the roles of `MaterialTheme.typography` and keep the system default typeface. Set quote sizes in `sp` too, so they follow the font size setting.
- Use one style of Material Symbols throughout, and show selection with fill.
- To match Draw On and Draw Off on Apple, animate `trimPathEnd` in an `AnimatedVectorDrawable` and play it with `rememberAnimatedVectorPainter`. `trimPathEnd` works only on strokes, and Material Symbols are filled outlines. Prepare a stroke path of the same shape for the symbols that need this effect.
- When the system turns animations off, show the final symbol at once.

**Interaction**

- Use `ModalBottomSheet` or a full screen for a focused task, `AlertDialog` to confirm an irreversible action, and `Snackbar` for a brief result.
- Show emphasis in this order: `Button`, `FilledTonalButton`, `OutlinedButton`, `TextButton`.
- Show depth with Material's tonal surfaces. Do not draw separate shadows.
- Announce state changes to TalkBack through semantics. Keep Material's minimum touch target size.

### Web, Windows, Linux

- Use the colors and typography of this document as they are. In CSS, import the variables from `@assets/design-tokens.css` and do not retype the values.
- Ship Pretendard in all three environments, so text looks the same whether or not it is installed. On the Web, serve Noto Serif KR as WOFF2 split by `unicode-range`.
- Show pressed and hover states with `action-hover`, and focus and selection with `action`.
- The CSS theme follows the `data-theme` attribute first, then the operating system setting when the attribute is absent.
- In Korean paragraphs, use `word-break: keep-all` with `overflow-wrap: anywhere`. In tables that compare numbers, use `tabular-nums`.
- Lucide's default stroke is thicker than the brand stroke. Set the stroke width to the value in `@docs/brand-guidelines.md`, and use `currentColor` so the icon follows the text color.
- Use `control-height` in `spacing` as the minimum height of buttons and inputs. Let the height grow when the text is larger or wraps.
- Do not imitate the controls or materials of Apple or Android.

## Do's and Don'ts

- Do not use lemon on buttons, warnings, badges, decoration, speech bubbles or large backgrounds. The only exception is the area inside the interval of the logo mark.
- Do not put lemon text or icons on a white background.
- Do not represent AI with purple gradients, glowing orbs, sparkles, brains, robots, circuits or space.
- Do not use the logo's brackets `[ )` in buttons, menus or body text.
- Do not type text to imitate the logo. Use the SVGs in `assets/logos`, and do not add gradients, shadows, outlines or rotation.
- In Korean text, do not mix 해요체 and 합니다체 on one screen.
- Do not address AI as a person or write as if it has feelings.

## References

When a rule is hard to build or judge, read the documents in its row. If this document and a platform document disagree, follow the split in Overview.

### Apple

Design guidance

| To check | Documents |
| --- | --- |
| Principles for each device | [iOS](https://developer.apple.com/design/human-interface-guidelines/designing-for-ios), [iPadOS](https://developer.apple.com/design/human-interface-guidelines/designing-for-ipados), [macOS](https://developer.apple.com/design/human-interface-guidelines/designing-for-macos) |
| iPhone Duo displays, bar placement and reserved regions | [Designing for iPhone Duo](https://developer.apple.com/kr/design/human-interface-guidelines/designing-for-iphone-duo) |
| Size changes, safe areas and multiple windows | [Layout](https://developer.apple.com/design/human-interface-guidelines/layout), [Multitasking](https://developer.apple.com/design/human-interface-guidelines/multitasking) |
| Tabs, sidebars, split views and toolbars | [Tab bars](https://developer.apple.com/design/human-interface-guidelines/tab-bars), [Sidebars](https://developer.apple.com/design/human-interface-guidelines/sidebars), [Split views](https://developer.apple.com/design/human-interface-guidelines/split-views), [Toolbars](https://developer.apple.com/design/human-interface-guidelines/toolbars) |
| macOS menus, settings and keyboard | [The menu bar](https://developer.apple.com/design/human-interface-guidelines/the-menu-bar), [Settings](https://developer.apple.com/design/human-interface-guidelines/settings), [Keyboards](https://developer.apple.com/design/human-interface-guidelines/keyboards) |
| Sheets and confirmations | [Sheets](https://developer.apple.com/design/human-interface-guidelines/sheets), [Alerts](https://developer.apple.com/design/human-interface-guidelines/alerts), [Action sheets](https://developer.apple.com/design/human-interface-guidelines/action-sheets) |
| Color, dark appearance and Liquid Glass | [Color](https://developer.apple.com/design/human-interface-guidelines/color), [Dark Mode](https://developer.apple.com/design/human-interface-guidelines/dark-mode), [Materials](https://developer.apple.com/design/human-interface-guidelines/materials) |
| Text styles and Dynamic Type | [Typography](https://developer.apple.com/design/human-interface-guidelines/typography) |
| Symbol weight and size, and when to use Draw On and Draw Off | [SF Symbols](https://developer.apple.com/design/human-interface-guidelines/sf-symbols), [Motion](https://developer.apple.com/design/human-interface-guidelines/motion) |
| Touch targets, gestures and VoiceOver | [Buttons](https://developer.apple.com/design/human-interface-guidelines/buttons), [Gestures](https://developer.apple.com/design/human-interface-guidelines/gestures), [Accessibility](https://developer.apple.com/design/human-interface-guidelines/accessibility), [VoiceOver](https://developer.apple.com/design/human-interface-guidelines/voiceover) |
| Labeling and reviewing AI output | [Generative AI](https://developer.apple.com/design/human-interface-guidelines/generative-ai) |

Implementation. Each version is the first iOS release that supports the API. If the deployment target is lower, branch with `#available` and provide a basic layout.

| To check | Documents |
| --- | --- |
| The full process of supporting iPhone Duo | [Preparing your app for iPhone Duo](https://developer.apple.com/documentation/technologyoverviews/preparing-your-app-for-iphone-duo) |
| Arranging two views, and the fold and camera areas | [ArrangementView](https://developer.apple.com/documentation/swiftui/arrangementview), [ReservedRegion](https://developer.apple.com/documentation/swiftui/reservedregion) (27.1) |
| Actions to keep in a narrow toolbar | [ToolbarItemVisibilityPriority](https://developer.apple.com/documentation/swiftui/toolbaritemvisibilitypriority), [ToolbarOverflowMenu](https://developer.apple.com/documentation/swiftui/toolbaroverflowmenu) (27.0), [ToolbarVerticalCompressionBehavior](https://developer.apple.com/documentation/swiftui/toolbarverticalcompressionbehavior) (27.1) |
| Navigation and how it adapts to width | [NavigationSplitView](https://developer.apple.com/documentation/swiftui/navigationsplitview) (16.0), [SidebarAdaptableTabViewStyle](https://developer.apple.com/documentation/swiftui/sidebaradaptabletabviewstyle) (18.0), [horizontalSizeClass](https://developer.apple.com/documentation/swiftui/environmentvalues/horizontalsizeclass) (13.0) |
| Restoring drafts and selection | [Restoring your app’s state with SwiftUI](https://developer.apple.com/documentation/swiftui/restoring-your-app-s-state-with-swiftui) |
| Applying Liquid Glass | [Adopting Liquid Glass](https://developer.apple.com/documentation/technologyoverviews/adopting-liquid-glass) |
| Registering the accent color | [Specifying your app’s color scheme](https://developer.apple.com/documentation/xcode/specifying-your-apps-color-scheme) |
| The quote typeface and Dynamic Type | [Applying custom fonts to text](https://developer.apple.com/documentation/swiftui/applying-custom-fonts-to-text) |
| Drawing symbols on and off | [DrawOnSymbolEffect](https://developer.apple.com/documentation/symbols/drawonsymboleffect), [DrawOffSymbolEffect](https://developer.apple.com/documentation/symbols/drawoffsymboleffect) (26.0), [symbolEffect](https://developer.apple.com/documentation/swiftui/view/symboleffect%28_:options:isactive:%29) (17.0) |
| Checking Reduce Motion | [accessibilityReduceMotion](https://developer.apple.com/documentation/swiftui/environmentvalues/accessibilityreducemotion) (13.0) |

### Android

| To check | Documents |
| --- | --- |
| Foldable aspect ratios, postures and continuity | [Learn about foldables](https://developer.android.com/develop/adaptive-apps/guides/foldables/learn-about-foldables.md.txt) |
| Reading the fold position and state | [Make your app fold aware](https://developer.android.com/develop/ui/compose/layouts/adaptive/foldables/make-your-app-fold-aware), [FoldingFeature](https://developer.android.com/reference/kotlin/androidx/window/layout/FoldingFeature) |
| Desktop window caption bars, resizing and multiple instances | [Support desktop windowing](https://developer.android.com/develop/adaptive-apps/guides/support-desktop-windowing.md.txt), [Desktop experiences](https://developer.android.com/design/ui/desktop) |
| Split screen and multiple windows | [Support multi-window mode](https://developer.android.com/develop/ui/compose/layouts/adaptive/support-multi-window-mode) |
| Window size classes and canonical layouts | [Use window size classes](https://developer.android.com/develop/ui/compose/layouts/adaptive/use-window-size-classes), [Canonical layouts](https://developer.android.com/develop/adaptive-apps/guides/canonical-layouts) |
| Adaptive navigation and list-detail | [Build adaptive navigation](https://developer.android.com/develop/ui/compose/layouts/adaptive/build-adaptive-navigation), [Build a list-detail layout](https://developer.android.com/develop/ui/compose/layouts/adaptive/list-detail) |
| Pre-release checks for large screens and foldables | [Adaptive app quality guidelines](https://developer.android.com/docs/quality-guidelines/adaptive-app-quality) |
| System bar and keyboard insets, and back | [About window insets](https://developer.android.com/develop/ui/compose/system/insets), [About Predictive back](https://developer.android.com/develop/ui/compose/system/predictive-back) |
| Restoring drafts and scroll position | [Save UI state in Compose](https://developer.android.com/develop/ui/compose/state-saving) |
| Keyboard, shortcut help, and drag and drop | [Handle keyboard actions](https://developer.android.com/develop/ui/compose/touch-input/keyboard-input/commands), [Keyboard Shortcuts Helper](https://developer.android.com/develop/ui/compose/touch-input/keyboard-input/keyboard-shortcuts-helper), [Drag and drop](https://developer.android.com/develop/ui/compose/touch-input/user-interactions/drag-and-drop) |
| Color roles and extended colors | [Color roles](https://m3.material.io/styles/color/roles), [Material Design 3 in Compose](https://developer.android.com/develop/ui/compose/designsystems/material3), [Custom design systems in Compose](https://developer.android.com/develop/ui/compose/designsystems/custom) |
| The quote typeface | [Work with fonts](https://developer.android.com/develop/ui/compose/text/fonts) |
| Material Symbols styles and fill | [Icons](https://m3.material.io/styles/icons/overview), [Material Symbols guide](https://developers.google.com/fonts/docs/material_symbols) |
| Drawing icons on and off | [Animated vector images in Compose](https://developer.android.com/develop/ui/compose/animation/vectors), [AnimatedVectorDrawable](https://developer.android.com/reference/android/graphics/drawable/AnimatedVectorDrawable) |
| TalkBack and semantics | [Accessibility in Jetpack Compose](https://developer.android.com/develop/ui/compose/accessibility), [Semantics](https://developer.android.com/develop/ui/compose/accessibility/semantics) |

### Web, Windows, Linux

| To check | Documents |
| --- | --- |
| Contrast and target size | [WCAG 2.2](https://www.w3.org/TR/WCAG22/), [Contrast (Minimum)](https://www.w3.org/WAI/WCAG22/Understanding/contrast-minimum.html), [Non-text Contrast](https://www.w3.org/WAI/WCAG22/Understanding/non-text-contrast.html), [Target Size (Minimum)](https://www.w3.org/WAI/WCAG22/Understanding/target-size-minimum.html) |
| Keyboard control of dialogs, menus and tabs | [ARIA Authoring Practices Guide](https://www.w3.org/WAI/ARIA/apg/) |
| Korean line breaking and typesetting | [Requirements for Hangul Text Layout and Typography](https://www.w3.org/TR/klreq/), [word-break](https://developer.mozilla.org/en-US/docs/Web/CSS/Reference/Properties/word-break), [overflow-wrap](https://developer.mozilla.org/en-US/docs/Web/CSS/Reference/Properties/overflow-wrap) |
| Number width in tables | [font-variant-numeric](https://developer.mozilla.org/en-US/docs/Web/CSS/Reference/Properties/font-variant-numeric) |
| Font files and splitting them | [Pretendard](https://github.com/orioncactus/pretendard), [Noto CJK](https://github.com/notofonts/noto-cjk), [unicode-range](https://developer.mozilla.org/en-US/docs/Web/CSS/Reference/At-rules/@font-face/unicode-range) |
| Themes and reduced motion | [prefers-color-scheme](https://developer.mozilla.org/en-US/docs/Web/CSS/Reference/At-rules/@media/prefers-color-scheme), [prefers-reduced-motion](https://developer.mozilla.org/en-US/docs/Web/CSS/Reference/At-rules/@media/prefers-reduced-motion) |
| Finding Lucide icons, stroke width and accessibility | [Icons](https://lucide.dev/icons/), [Stroke width](https://lucide.dev/guide/react/basics/stroke-width), [Accessibility](https://lucide.dev/how-to/accessibility) |
| Drawing an icon the set lacks | [Lucide design language](https://lucide.dev/contribute/icons/design-principles) |
| Windows and Linux desktop conventions | [Design Windows apps](https://learn.microsoft.com/en-us/windows/apps/design/), [Keyboard interactions](https://learn.microsoft.com/en-us/windows/apps/develop/input/keyboard-interactions), [GNOME Human Interface Guidelines](https://developer.gnome.org/hig/) |
