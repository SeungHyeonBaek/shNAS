# shNAS DESIGN.md

## Product character
shNAS is a personal NAS/file manager, not a marketing SaaS dashboard. Its default theme is **Editorial NAS / Physical Workspace**: warm paper, black ink, acid-lime action color, square geometry, restrained offset shadows. The interface should feel like a carefully built desktop utility with a tactile edge.

Custom Persona4 and DragonBall themes are separate visual layers. Default-theme rules must not flatten or leak into those themes unless the change is structural/accessibility related.

## Visual hierarchy
- Background: warm paper or dark charcoal grid. The grid is atmosphere, never the primary content.
- Surface levels: page -> data surface -> transient surface. Do not create many near-identical bordered boxes.
- Lime is scarce. Use it for primary action, selection/current state, progress, drag target, and small focus accents.
- Ink is the structural color: type, rules, button back plates, high-priority surfaces.
- Avoid glassmorphism, large blur, soft generic SaaS cards, excessive pills, and decorative gradients.

## Typography
- Product UI uses the system sans stack already in the app.
- Headlines are compact and editorial; data and filenames are calmer.
- Filename is the strongest text inside a row. Type/size/date are secondary.
- Small uppercase kicker labels are allowed for workspace/system context only.

## Spacing and density
- Use a 4px base rhythm.
- Desktop data UI should be dense but breathable.
- S / M / L is a real density setting, not an icon-size toggle:
  - Compact: ~48px rows, ~28px icon zone, minimal metadata.
  - Cozy: ~62px rows, ~40px icon zone.
  - Roomy: ~96px rows, ~68px icon zone, secondary metadata visible.
- Mobile uses finger-sized controls (44–48px) while keeping file rows information-dense.

## File icon system
- Never use Unicode glyphs as file/folder icons.
- Use semantic inline SVG with a shared 24x24, ~1.7px rounded-line language.
- Required families: folder, secure folder, generic file, document/text, PDF, image, video, audio, archive, code.
- Color is a restrained type cue, not a filled badge. Folder gold, PDF muted red, image blue, video violet, audio amber, archive purple, code green, text/document blue-gray.
- Compact and Cozy use mostly bare icons. Roomy may use a subtle physical plate.
- A secure folder is a folder plus lock semantics, not a completely unrelated icon.

## Motion
Motion communicates state. Every animation needs a trigger, a short active beat, and a settled end state.
- Routine interaction: ~120–220ms.
- Large transient surface: up to ~280ms.
- Do not rotate or float an entire file tile just because it is hovered.
- Folder hover/tap: the folder layers subtly separate/open.
- Folder drag target: opening increases to communicate "drop here".
- Upload: arrow nudge while active; verification may rotate; completion settles to a check.
- Search/close, expand/collapse, favorite on/off should animate only the meaningful SVG parts when practical.
- No decorative looping motion except a clearly active operation.
- Respect prefers-reduced-motion.

## Controls
There are five control roles:
1. Primary — lime front plate + dark physical back plate.
2. Secondary — panel front plate + same physical back plate.
3. Ghost — sort headers, breadcrumbs, quiet navigation; no physical back plate.
4. Segmented — scope and density selectors; one connected group, selected state does not invert on hover.
5. Danger — destructive actions, used sparingly.

Physical buttons use a consistent two-layer model: ~2px back plate, ~3px on hover, front plate presses into the back plate on active. Segmented controls and sort headers stay flat.

## Navigation
- Desktop uses a stable left workspace rail plus a restrained top header.
- Active destination is unmistakable, but inactive destinations stay quiet.
- Mobile is not a squeezed desktop rail. Use a bottom navigation/control shelf, full-width search when relevant, and move lower-priority tools into a More sheet.
- Breadcrumbs communicate location and are valid drag destinations.

## File list
- A file row is a data row first, card second.
- Filename > metadata > row action.
- Hover must never reduce contrast. Use a subtle lime-tinted wash and a thin left accent.
- Selected and drag-target states must be visually stronger than hover.
- More menu is discoverable on pointer hover/focus and always touch-accessible.
- Grid view is image/card oriented; list view stays table-like.

## Empty, loading, and long-running states
- Empty states explain what happened and offer the most relevant next action.
- In writable empty folders: primary "Upload" and secondary "New folder".
- Search-empty does not offer unrelated actions; it suggests changing the query/filter.
- Upload/backup/scan work should expose status, progress, failure, retry, and completed state rather than only a spinner.
- Long-running status rows should preserve layout while status changes.

## Mobile web and Android WebView
- Design mobile web and the Android WebView as first-class surfaces.
- Respect safe-area insets and --shnas-android-nav-bottom.
- Hide hover-only effects on coarse pointers; replace them with press/state feedback.
- When the soft keyboard opens, fixed navigation must not cover inputs or primary actions.
- Rows prioritize icon + filename + one useful metadata line + actions.
- Native Android helper screens should mirror the same dark paper / ink / lime hierarchy and 48dp action sizing.

## Accessibility and performance
- Visible focus uses the lime/ink system and is never removed without a replacement.
- Text and icons keep readable contrast in light and dark themes.
- State must not be communicated by color alone.
- Avoid backdrop-filter on persistent app chrome.
- Prefer transform/opacity and small SVG path motion. Avoid DOM-observer animation loops.
- Touch targets >= 44px where possible.

## Reference interpretation
Use references as systems, not templates:
- Refero / Mac-app references -> density, tables, navigation, product restraint.
- 60fps / animated-icon references -> meaningful state transitions and timing.
- loadmo.re / Viewport mobile -> mobile-specific composition and tactile interaction.
- posts.design / Godly / Design-on-X -> selective delight, especially folder/file interactions.
- CTA.gallery / Supahero -> login, onboarding, empty-state and primary-action clarity, not dense file tables.
- Navbar Gallery -> stable navigation hierarchy and deliberate active states.

## Review checklist
Before shipping a UI change, verify:
- Light and dark contrast.
- 360 / 390 / 430 mobile widths and desktop.
- S / M / L dimensions change meaningfully.
- Mouse hover, keyboard focus, touch press.
- No horizontal overflow.
- No button state changes text to invisible colors.
- No Unicode file icons.
- Reduced-motion path.
- Persona4 / DragonBall are not accidentally restyled.
- Repeated page/button interaction does not block the main thread.


## SVG and clipping rules (design11)
- Every SVG sprite wrapper that contains `<use href="#i-…">` must declare `viewBox="0 0 24 24"`. Never rely on CSS width/height as the SVG user coordinate system.
- Icon motion may transform internal paths, never the whole file tile. Root icon SVGs used for micro-motion must allow overflow so 1–3 px transforms are not shaved off.
- Toolbars must reserve physical-shadow paint space in their parent. Do not place double-layer controls inside an `overflow:hidden`/`overflow:auto` ancestor unless shadow clearance is explicitly reserved.
- Header search, standalone toolbar buttons, and the grouped view switcher share a 40 px outer control rhythm. Segmented children stay flat; the group owns the back plate.
- Roomy file rows are larger through row rhythm, glyph size, and metadata—not giant bordered icon squares.

## Physical control and tooltip rules (design12)
- A standalone command button must visibly read as two plates: a front surface plus a 3 px theme-aware rear plate; hover increases the rear offset to 4 px and press collapses it.
- The rear plate is `var(--shadow-ink)`: dark ink in light mode and light paper in dark mode. Never hard-code a dark rear plate that disappears against the dark canvas.
- Segmented controls, sort headers, breadcrumbs, rail navigation, and bottom navigation remain flat; the containing group may own one rear plate.
- Never reuse the same pseudo-element for decoration and tooltip content. Account/avatar controls have no decorative always-on status dot unless it reflects real live state.
- Empty `data-tip` values must never paint a tooltip shell. Right-edge tooltips align inward so they cannot be clipped by the viewport.
