#![forbid(unsafe_code)]

// The `mimalloc` feature: see Cargo.toml.
#[cfg(all(feature = "mimalloc", not(target_arch = "wasm32")))]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

mod cli;

fn main() -> anyhow::Result<()> {
    cli::run()
}
