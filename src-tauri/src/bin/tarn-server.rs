//! Tarn in the browser, hosted at home. See SERVER.md.
fn main() {
    tarn_lib::init_tls();
    tarn_lib::server::run();
}
