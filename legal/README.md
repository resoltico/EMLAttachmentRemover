# Third-party notices

`cargo xtask notices --target <triple> --out <file>` generates CLI notices from
cargo-about's locked normal/build graph. Add `--app` for the software-rendered
desktop graph. Generate notices for the single target included in each archive;
ARM and Intel macOS distributions are separate.
App notice generation uses Git to verify the reviewed graphic blob IDs.
The output includes the selected compiler's complete Rust standard-library
copyright HTML from its sysroot. `legal/about.toml` selects accepted licenses. `legal/about-windows.toml`
adds clarifications for the Windows CLI dependencies;
`deny.toml` checks workspace dependency policy, including development inputs.

Linux CLI notices also include the complete [musl 1.2.5 COPYRIGHT](upstream/musl/COPYRIGHT-1.2.5.txt)
from the upstream release. The pinned Rust toolchain bundles this version with
upstream Rust's backported fixes. Check the [Rust build recipe](https://github.com/rust-lang/rust/blob/20ddd01716a87c0fcf06ae4752d85a4abc15bcdf/src/ci/docker/scripts/musl-toolchain.sh)
for the selected compiler revision when updating the toolchain.

The [Slint graphics notice](slint/graphics-notices.txt) records the reviewed Slint
release and upstream commit. The Slint manifest at that commit identifies its
license options. The generator includes the selected `GPL-3.0-only` text, compatible
with the original AGPL-3.0-only project modules under
[section 13 of GPLv3](https://www.gnu.org/licenses/gpl-3.0.html#section13) and
[AGPLv3](https://www.gnu.org/licenses/agpl-3.0.html#section13).
The upstream `REUSE.toml` at that commit gives the separate CC-BY-ND-4.0 terms
for the badge SVGs in AboutSlint.
App notices also include `slint/graphics-notices.txt` and the complete
`slint/CC-BY-ND-4.0.txt`: these identify the badges and the Apache-2.0 Material
Icons submenu arrow embedded by the Cupertino widgets. Preserve the branding,
asset-specific attribution and upstream license text when updating inputs.

The retained `upstream/` and `objc2/LICENSE.md` files supply full AccessKit,
objc2, Lyon, rspolib and taffy legal material omitted by the registry packages or
cargo-about's selected text. App notices append these texts verbatim. Their
filenames identify retained source material; check the upstream licensing when
updating these dependencies. The Taffy supplement is its complete
[resolved upstream license](https://github.com/DioxusLabs/taffy/blob/0064bd54cbe38bf1d8bcd6ec6ab0704d45fb048a/LICENSE).

Build archives with `cargo xtask dist`; each archive includes its generated
notices, the project's LICENSE, PROJECT-NOTICE.md, LICENSE-COMMERCIAL.md,
and SOURCE.txt. The separately checksummed Corresponding Source
archive is produced by `cargo xtask source`. Native toolchain and SDK licensing remains
subject to the platform's terms.
