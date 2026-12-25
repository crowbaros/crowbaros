// SPDX-License-Identifier: MIT
//! The fonts and icon packs CrowbarOS knows how to install. Each names fixed addresses of its
//! official release and the digest of every download, so nothing else is ever unpacked.

/// What a pack adds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    InterfaceFont,
    MonospaceFont,
    Icons,
}

/// One font family or icon pack that can be installed with one choice.
#[derive(Debug, PartialEq, Eq)]
pub struct Pack {
    pub id: &'static str,
    pub kind: Kind,
    /// The name people know it by.
    pub name: &'static str,
    /// What the desktop settings take and Fontconfig finds: a font's own family name.
    pub family: &'static str,
    /// The license, as its SPDX identifier.
    pub license: &'static str,
    /// Where the release comes from, without the scheme.
    pub site: &'static str,
    pub(super) downloads: &'static [Download],
}

impl Pack {
    /// How much an install downloads, in bytes.
    pub fn bytes(&self) -> u64 {
        self.downloads.iter().map(|download| download.bytes).sum()
    }

    pub fn is_font(&self) -> bool {
        self.kind != Kind::Icons
    }
}

/// The name people know a font family by: the catalog's for a font it can install, else its own.
pub fn font_title(family: &str) -> &str {
    PACKS
        .iter()
        .find(|pack| pack.is_font() && pack.family == family)
        .map_or(family, |pack| pack.name)
}

/// The family a font is chosen by, for either name of a catalog font.
pub(super) fn font_family(name: &str) -> &str {
    PACKS
        .iter()
        .find(|pack| pack.is_font() && pack.name.eq_ignore_ascii_case(name))
        .map_or(name, |pack| pack.family)
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Download {
    pub(super) url: &'static str,
    pub(super) sha256: &'static str,
    pub(super) bytes: u64,
    pub(super) take: Take,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Take {
    File(&'static str),
    Files(Archive, &'static [&'static str]),
    Icons {
        folders: &'static [&'static str],
        license: &'static str,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Archive {
    TarXz,
    Zip,
}

pub const PACKS: &[Pack] = &[
    Pack {
        id: "inter",
        kind: Kind::InterfaceFont,
        name: "Inter",
        family: "Inter",
        license: "OFL-1.1",
        site: "github.com/rsms/inter",
        downloads: &[
            Download {
                url: "https://raw.githubusercontent.com/rsms/inter/5fa70f6e8c0ecad97544e19aba2d5062aa8c3e7a/docs/font-files/Inter-Regular.otf",
                sha256: "a7e791e8f5a0fb02b65663f7fca73e1d1ca9543f772ad480cbd76f4e3fe3f8cc",
                bytes: 258_992,
                take: Take::File("Inter-Regular.otf"),
            },
            Download {
                url: "https://raw.githubusercontent.com/rsms/inter/5fa70f6e8c0ecad97544e19aba2d5062aa8c3e7a/docs/font-files/Inter-SemiBold.otf",
                sha256: "8c1990b6012254ea2b487161697d107357dd0ee55811cfd91c8c11227bbef457",
                bytes: 270_760,
                take: Take::File("Inter-SemiBold.otf"),
            },
            Download {
                url: "https://raw.githubusercontent.com/rsms/inter/5fa70f6e8c0ecad97544e19aba2d5062aa8c3e7a/docs/font-files/Inter-Bold.otf",
                sha256: "1e9dfd6a6e33ac63a8fe3b4ed7ae0df9eac2d0b25e444e8e7daef4ac77943fc1",
                bytes: 271_436,
                take: Take::File("Inter-Bold.otf"),
            },
            Download {
                url: "https://raw.githubusercontent.com/rsms/inter/5fa70f6e8c0ecad97544e19aba2d5062aa8c3e7a/docs/font-files/Inter-Italic.otf",
                sha256: "45ecfe6cbadfd4803de6214e02c336a95163a7703973bc8a5ce7ac2d174ecaf7",
                bytes: 271_400,
                take: Take::File("Inter-Italic.otf"),
            },
            Download {
                url: "https://raw.githubusercontent.com/rsms/inter/5fa70f6e8c0ecad97544e19aba2d5062aa8c3e7a/LICENSE.txt",
                sha256: "4d7d9c95e7d7f2f0ebf76d5e0b344826b74e903a34028ee18ab54bb639e45906",
                bytes: 4_426,
                take: Take::File("LICENSE.txt"),
            },
        ],
    },
    Pack {
        id: "geist",
        kind: Kind::InterfaceFont,
        name: "Geist",
        family: "Geist",
        license: "OFL-1.1",
        site: "github.com/vercel/geist-font",
        downloads: &[
            Download {
                url: "https://raw.githubusercontent.com/vercel/geist-font/19e90e6e903e70e266ea6ad7f545115bf65ee293/fonts/Geist/ttf/Geist-Regular.ttf",
                sha256: "85a1c6b18a6b0a06dfe9fd4f6d6a5d4979f74ec861eaef4bc7868b5492b8a117",
                bytes: 126_048,
                take: Take::File("Geist-Regular.ttf"),
            },
            Download {
                url: "https://raw.githubusercontent.com/vercel/geist-font/19e90e6e903e70e266ea6ad7f545115bf65ee293/fonts/Geist/ttf/Geist-SemiBold.ttf",
                sha256: "b9f52322d6d20a7ff1e7fe1310ff12ec851aebb83d24f8b4f1d4149298f489b2",
                bytes: 127_872,
                take: Take::File("Geist-SemiBold.ttf"),
            },
            Download {
                url: "https://raw.githubusercontent.com/vercel/geist-font/19e90e6e903e70e266ea6ad7f545115bf65ee293/fonts/Geist/ttf/Geist-Bold.ttf",
                sha256: "3f21f02b827228c3f0c5fb230d027b5a1a263013618e8052bc1b3c5692812c88",
                bytes: 128_824,
                take: Take::File("Geist-Bold.ttf"),
            },
            Download {
                url: "https://raw.githubusercontent.com/vercel/geist-font/19e90e6e903e70e266ea6ad7f545115bf65ee293/fonts/Geist/ttf/Geist-Italic.ttf",
                sha256: "be622eb7f66b89bd64575fca1436192019c923e2cd3cc9abe7506a9c50c9f5ba",
                bytes: 128_284,
                take: Take::File("Geist-Italic.ttf"),
            },
            Download {
                url: "https://raw.githubusercontent.com/vercel/geist-font/19e90e6e903e70e266ea6ad7f545115bf65ee293/OFL.txt",
                sha256: "021caa749f89fecd7c2e40a50499de29e84d2bc19251659b47d499c2fbfffc17",
                bytes: 4_384,
                take: Take::File("LICENSE.txt"),
            },
        ],
    },
    Pack {
        id: "ibm-plex-sans",
        kind: Kind::InterfaceFont,
        name: "IBM Plex Sans",
        family: "IBM Plex Sans",
        license: "OFL-1.1",
        site: "github.com/IBM/plex",
        downloads: &[
            Download {
                url: "https://raw.githubusercontent.com/IBM/plex/242c4cccd37e87985a5337815c99b960ef13c65c/IBM-Plex-Sans/fonts/complete/ttf/IBMPlexSans-Regular.ttf",
                sha256: "975dcda37d80f038dcd143c22e33ca2d97a0cc5a929aace1c749153b0fe1afa5",
                bytes: 200_500,
                take: Take::File("IBMPlexSans-Regular.ttf"),
            },
            Download {
                url: "https://raw.githubusercontent.com/IBM/plex/242c4cccd37e87985a5337815c99b960ef13c65c/IBM-Plex-Sans/fonts/complete/ttf/IBMPlexSans-SemiBold.ttf",
                sha256: "a20caf8286023a6a7a85e40b1d2a4ae9fc3e3b1f9eda8f4c542dd4986af67bb1",
                bytes: 202_632,
                take: Take::File("IBMPlexSans-SemiBold.ttf"),
            },
            Download {
                url: "https://raw.githubusercontent.com/IBM/plex/242c4cccd37e87985a5337815c99b960ef13c65c/IBM-Plex-Sans/fonts/complete/ttf/IBMPlexSans-Bold.ttf",
                sha256: "9e6c74a889a700d707613d24548fe4ffa6bc59559a0689d2cf9e133bdcdafb2f",
                bytes: 200_872,
                take: Take::File("IBMPlexSans-Bold.ttf"),
            },
            Download {
                url: "https://raw.githubusercontent.com/IBM/plex/242c4cccd37e87985a5337815c99b960ef13c65c/IBM-Plex-Sans/fonts/complete/ttf/IBMPlexSans-Italic.ttf",
                sha256: "a9c6ef9942c49e49d11e11a6dacc0b3a087978757e9b22a06b8ac22a6400fb15",
                bytes: 207_920,
                take: Take::File("IBMPlexSans-Italic.ttf"),
            },
            Download {
                url: "https://raw.githubusercontent.com/IBM/plex/242c4cccd37e87985a5337815c99b960ef13c65c/LICENSE.txt",
                sha256: "7e6b2818edbd8f6a01ae80641cc8f16a51080d08fb4e532be3a0b6f74adb07da",
                bytes: 4_456,
                take: Take::File("LICENSE.txt"),
            },
        ],
    },
    Pack {
        id: "jetbrains-mono",
        kind: Kind::MonospaceFont,
        name: "JetBrains Mono Nerd Font",
        family: "JetBrainsMono Nerd Font",
        license: "OFL-1.1",
        site: "github.com/ryanoasis/nerd-fonts",
        downloads: &[Download {
            url: "https://github.com/ryanoasis/nerd-fonts/releases/download/v3.5.1/JetBrainsMono.tar.xz",
            sha256: "04d5e8f903693f9dd13e16f867e994834e681eb3c72c0d337a770dcda09010cf",
            bytes: 7_284_244,
            take: Take::Files(
                Archive::TarXz,
                &[
                    "JetBrainsMonoNerdFont-Regular.ttf",
                    "JetBrainsMonoNerdFont-SemiBold.ttf",
                    "JetBrainsMonoNerdFont-Bold.ttf",
                    "JetBrainsMonoNerdFont-Italic.ttf",
                    "OFL.txt",
                ],
            ),
        }],
    },
    Pack {
        id: "fira-code",
        kind: Kind::MonospaceFont,
        name: "Fira Code Nerd Font",
        family: "FiraCode Nerd Font",
        license: "OFL-1.1",
        site: "github.com/ryanoasis/nerd-fonts",
        downloads: &[Download {
            url: "https://github.com/ryanoasis/nerd-fonts/releases/download/v3.5.1/FiraCode.tar.xz",
            sha256: "68e3bd6164864b8b514605bc34e3a87ac401c8c48682fcce6478c70263340207",
            bytes: 3_061_404,
            take: Take::Files(
                Archive::TarXz,
                &[
                    "FiraCodeNerdFont-Regular.ttf",
                    "FiraCodeNerdFont-SemiBold.ttf",
                    "FiraCodeNerdFont-Bold.ttf",
                    "LICENSE",
                ],
            ),
        }],
    },
    Pack {
        id: "cascadia-mono",
        kind: Kind::MonospaceFont,
        name: "Cascadia Mono Nerd Font",
        family: "CaskaydiaMono Nerd Font",
        license: "OFL-1.1",
        site: "github.com/ryanoasis/nerd-fonts",
        downloads: &[Download {
            url: "https://github.com/ryanoasis/nerd-fonts/releases/download/v3.5.1/CascadiaMono.tar.xz",
            sha256: "e4fe0248bbe2558e907d26b55ed287403972f946239a4ea3f7a8afd3365ad6ba",
            bytes: 3_577_856,
            take: Take::Files(
                Archive::TarXz,
                &[
                    "CaskaydiaMonoNerdFont-Regular.ttf",
                    "CaskaydiaMonoNerdFont-SemiBold.ttf",
                    "CaskaydiaMonoNerdFont-Bold.ttf",
                    "CaskaydiaMonoNerdFont-Italic.ttf",
                    "LICENSE",
                ],
            ),
        }],
    },
    Pack {
        id: "maple-mono",
        kind: Kind::MonospaceFont,
        name: "Maple Mono Nerd Font",
        family: "Maple Mono NF",
        license: "OFL-1.1",
        site: "github.com/subframe7536/maple-font",
        downloads: &[Download {
            url: "https://github.com/subframe7536/maple-font/releases/download/v7.9/MapleMono-NF-unhinted.zip",
            sha256: "8248d6260660be1066b5ebe90d25131582df8383f38db1c284dd1f2dc9d2b46e",
            bytes: 20_560_550,
            take: Take::Files(
                Archive::Zip,
                &[
                    "MapleMono-NF-Regular.ttf",
                    "MapleMono-NF-SemiBold.ttf",
                    "MapleMono-NF-Bold.ttf",
                    "MapleMono-NF-Italic.ttf",
                    "LICENSE.txt",
                ],
            ),
        }],
    },
    Pack {
        id: "iosevka",
        kind: Kind::MonospaceFont,
        name: "Iosevka Nerd Font",
        family: "Iosevka Nerd Font",
        license: "OFL-1.1",
        site: "github.com/ryanoasis/nerd-fonts",
        downloads: &[
            Download {
                url: "https://raw.githubusercontent.com/ryanoasis/nerd-fonts/b894ea7803af6aade63d60a4381e006098ec9c4d/patched-fonts/Iosevka/IosevkaNerdFont-Regular.ttf",
                sha256: "5e3f3b0a70fcdc5f1ace66ecad69b9913dfd8822fee221dc5e552c7dbc8c17df",
                bytes: 14_447_488,
                take: Take::File("IosevkaNerdFont-Regular.ttf"),
            },
            Download {
                url: "https://raw.githubusercontent.com/ryanoasis/nerd-fonts/b894ea7803af6aade63d60a4381e006098ec9c4d/patched-fonts/Iosevka/IosevkaNerdFont-SemiBold.ttf",
                sha256: "6b9181ee27fe6f1b5087969cfcc0f3cd9547e84cc1148c3011574ffaa56c92e3",
                bytes: 14_463_604,
                take: Take::File("IosevkaNerdFont-SemiBold.ttf"),
            },
            Download {
                url: "https://raw.githubusercontent.com/ryanoasis/nerd-fonts/b894ea7803af6aade63d60a4381e006098ec9c4d/patched-fonts/Iosevka/IosevkaNerdFont-Bold.ttf",
                sha256: "29c6bd119feda2d40e37f5ed98fcd7e6c87d2afa2edf950ed61c1292b23bd434",
                bytes: 14_499_172,
                take: Take::File("IosevkaNerdFont-Bold.ttf"),
            },
            Download {
                url: "https://raw.githubusercontent.com/ryanoasis/nerd-fonts/b894ea7803af6aade63d60a4381e006098ec9c4d/patched-fonts/Iosevka/IosevkaNerdFont-Italic.ttf",
                sha256: "9b067bda7f4875da9807938b4db675265b91491d240776beb498e7e6e24c5d6c",
                bytes: 15_035_104,
                take: Take::File("IosevkaNerdFont-Italic.ttf"),
            },
            Download {
                url: "https://raw.githubusercontent.com/ryanoasis/nerd-fonts/b894ea7803af6aade63d60a4381e006098ec9c4d/patched-fonts/Iosevka/LICENSE.md",
                sha256: "7484961b97b41985d54c21700e53f7142a7007d72401acbd32c0b9c6a5a0b558",
                bytes: 4_493,
                take: Take::File("LICENSE.txt"),
            },
        ],
    },
    Pack {
        id: "papirus",
        kind: Kind::Icons,
        name: "Papirus",
        family: "Papirus",
        license: "GPL-3.0",
        site: "github.com/PapirusDevelopmentTeam/papirus-icon-theme",
        downloads: &[Download {
            url: "https://codeload.github.com/PapirusDevelopmentTeam/papirus-icon-theme/tar.gz/refs/tags/20260801",
            sha256: "646f622e9e7e9e65eef9d0ab58999d4920ddb33d98e6a75232627cfe3bd508f9",
            bytes: 33_053_628,
            take: Take::Icons {
                folders: &["papirus-icon-theme-20260801/Papirus/64x64/apps"],
                license: "papirus-icon-theme-20260801/LICENSE",
            },
        }],
    },
    Pack {
        id: "numix-circle",
        kind: Kind::Icons,
        name: "Numix Circle",
        family: "Numix Circle",
        license: "GPL-3.0",
        site: "github.com/numixproject/numix-icon-theme-circle",
        downloads: &[Download {
            url: "https://codeload.github.com/numixproject/numix-icon-theme-circle/tar.gz/refs/tags/26.02.21",
            sha256: "0a64821bc9ce005be4d2d2786bcbbfb0e908932e1c3c4cf65859da2cccd598ba",
            bytes: 2_647_053,
            take: Take::Icons {
                folders: &["numix-icon-theme-circle-26.02.21/Numix-Circle/48/apps"],
                license: "numix-icon-theme-circle-26.02.21/LICENSE",
            },
        }],
    },
    Pack {
        id: "tela",
        kind: Kind::Icons,
        name: "Tela",
        family: "Tela",
        license: "GPL-3.0",
        site: "github.com/vinceliuice/Tela-icon-theme",
        downloads: &[Download {
            url: "https://codeload.github.com/vinceliuice/Tela-icon-theme/tar.gz/refs/tags/2026-07-07",
            sha256: "6b8c28f637067a15551459ab90e6720c5aba1215b777b6f1f506fea188a1ddf9",
            bytes: 3_519_076,
            take: Take::Icons {
                folders: &[
                    "Tela-icon-theme-2026-07-07/src/scalable/apps",
                    "Tela-icon-theme-2026-07-07/links/scalable/apps",
                ],
                license: "Tela-icon-theme-2026-07-07/COPYING",
            },
        }],
    },
];
