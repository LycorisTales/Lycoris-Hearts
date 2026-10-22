# Engine tests

The default suite uses synthetic fixtures. `tests/unit/` contains tests that
need private implementation access; the integration modules beside this file
exercise the public API through `suite.rs`. Unit test modules are compiled only
for tests and are not part of release builds.

```powershell
cargo test -p lycoris-engine
```
