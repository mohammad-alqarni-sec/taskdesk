# Contributing

Bug reports and small, focused pull requests are welcome.

## Before a pull request

You need stable Rust with the MSVC tools and the Windows SDK.

```powershell
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

## Checks on a real window

These need Python 3 and Pillow. They run on temporary copies with their own data, so your tasks are not touched.

| Command | What it checks |
| --- | --- |
| `python tools/ui_test.py` | Dragging, clicking, panels, long lists, several simulated screens |
| `python tools/lifecycle_test.py quiet` | Start, lock, sleep, crash and shortcut handling |
| `python tools/lifecycle_test.py desktop` | The real desktop. It minimises your open windows and restores them, so let it finish |
| `python tools/measure.py` | Memory, CPU and return times |
| `python tools/shots.py` | Takes the pictures in `docs/images` |

Run the `panels` and `clicks` groups on their own, because test copies running side by side cover each other.

`tools/Package.ps1` builds the package in `dist`. See [the architecture](docs/ARCHITECTURE.md) for how the parts fit together.
