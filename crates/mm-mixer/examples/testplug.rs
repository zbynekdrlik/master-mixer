//! Writes the plug-in of the tests into a folder, for the test that installs the mixer. Cargo
//! builds it by itself for nobody else.

fn main() -> std::io::Result<()> {
    let folder = std::env::args_os().nth(1);
    let folder = folder.ok_or_else(|| std::io::Error::other("which folder?"))?;
    astack_testplug::install(folder.as_ref()).map(drop)
}
