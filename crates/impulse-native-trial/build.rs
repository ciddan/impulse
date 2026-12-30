fn main() {
    #[cfg(feature = "bundled")]
    windows_reactor_setup::as_self_contained();
}
