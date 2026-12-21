# Vendored crates

## librespot-core 0.8.0

Unchanged from crates.io except `Session::check_catalogue` in
`src/session.rs`: upstream calls `std::process::exit(1)` as soon as a
non-Premium (Free) Spotify account connects, which would close Tarn. Here it
only logs a warning: a Free account can still sign in, search and browse, and
its songs play from YouTube Music (Spotify refuses Free accounts the audio
keys). Applied through `[patch.crates-io]` in `../Cargo.toml`.

To update: copy the new release from `~/.cargo/registry/src/*/librespot-core-<v>`
and make the same change.

Also `#[expect(deprecated)]` → `#[allow(deprecated)]` in `src/authentication.rs`, so the
path build has no warning.
