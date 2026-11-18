# ARTIKA Mass Unfollow

Carried over unchanged from ARTIKA 1.3.14 (artika-control-plane `desktop/src/main/x-unfollow`, 53531c9). Super ARTIKA injects `queue.js` + `content.js` into X pages (app/src-tauri/src/main.rs); the queue test runs in CI with `node --test`.

Built into ARTIKA's X page controls. Open the signed-in profile's own Following page (`x.com/<handle>/following`) and the **ARTIKA · Mass unfollow** panel appears in the bottom-right corner.

## Controls (1.2.0)

- **Unfollow all** — unfollows every account in the list, one after another, scrolling to load more until the list ends.
- **Not following back** — same, but skips rows that show X's "Follows you" badge.
- **Stop** — aborts the run. An unfollow that was already submitted can still complete.
- **Never unfollow these accounts** — handles to keep, with or without `@`, separated by commas or spaces. Applies to both buttons and is remembered per profile.
- **Stop after one minute** — optional; off by default.

There is no scan or selection step: a button press starts immediately and keeps going.

## Behaviour

- One account at a time, with a 1.2–2.2 second pause between accounts. X's confirmation sheet is confirmed automatically.
- A row that does not respond is skipped and the run continues. Five failures in a row stop the run.
- The run stops by itself when X shows a rate-limit or error notice, when the page or signed-in account changes, or when no more accounts load.
- It never starts on its own and never resumes after a reload.

X restricts bulk automation and can limit or suspend accounts that unfollow too quickly; large lists are safer in several shorter runs. Following again must be done manually.

## Files

`queue.js` is the loop (unit-tested in `../x-unfollow.test.js`); `content.js` is the page adapter and panel. To use outside ARTIKA, load this directory unpacked from `chrome://extensions`. No cookie, password, network or broad browser permissions are requested.

This is an independently implemented ARTIKA tool whose controls follow the public "X (Twitter) Mass Unfollow" extension (ALL / NOT FOLLOWING / STOP, exclude list, stop after one minute); no source was copied.
