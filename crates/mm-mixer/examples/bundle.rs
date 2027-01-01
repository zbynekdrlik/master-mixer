//! Writes the installer into the folder of a release, beside the program and `app.ps1`.

fn main() -> std::io::Result<()> {
    let folder = std::env::args_os().nth(1);
    let folder = folder.ok_or_else(|| std::io::Error::other("which folder?"))?;
    wstack_install::write(folder.as_ref(), env!("CARGO_PKG_VERSION"))
}
