//! Dumps whose headers are often wrong: the CRC of the program and the patterns, and the
//! mapper and the nametables that they need.
//!
//! Source: the software list of MAME, hash/nes.xml (CC0-1.0), which names the board and
//! the nametables of each dump. The NESdev wiki has the number of each board.

use crate::cartridge::Mirroring;

const H: Mirroring = Mirroring::Horizontal;
const V: Mirroring = Mirroring::Vertical;
const F: Mirroring = Mirroring::FourScreen;

/// Games that never turn off the interrupt of the frame counter, which is on when a
/// console starts. They only run on copies of the console without it.
pub const NEED_A_CLONE: &[u32] = &[
    0xFFB3E74A, // Colour 2001 Streetfighter II
];

/// In the order of the CRC
#[rustfmt::skip]
const CORRECTIONS: &[(u32, u16, Mirroring)] = &[
    (0x00837960, 4, H), // King's Quest V (USA)
    (0x00E95D86, 2, V), // Jimmy Connors Tennis (USA)
    (0x0554394F, 79, V), // Metal Fighter μ (Japan, Hacker)
    (0x0809E07E, 2, V), // Daiva Story 6: Imperial of Nirsartia (FMG pirate)
    (0x0C7A7B3E, 0, V), // Obake no Q Tarou - Wanwan Panic (FMG pirate)
    (0x0D98DB53, 114, H), // Pocohontos (Asia)
    (0x0E30EAC6, 3, H), // Arkanoid (FMG pirate)
    (0x0FFDE258, 206, H), // Fantasy Zone (USA)
    (0x11D08CC6, 11, V), // Metal Fighter μ (USA)
    (0x1306EE62, 90, H), // Aladdin (Asia, alt 2)
    (0x139EB5B5, 206, H), // Indiana Jones and the Temple of Doom (USA, Tengen)
    (0x1771EA8F, 3, V), // Athletic World (USA)
    (0x1B0909AB, 3, V), // Star Soldier (FMG pirate)
    (0x1B71CCDB, 4, H), // Gauntlet II (USA)
    (0x1D0F4D6B, 2, V), // The Black Bass (USA)
    (0x1D41CC8C, 3, V), // Gyruss (USA)
    (0x22A228BD, 3, H), // Tiger-Heli (FMG pirate)
    (0x231BC76E, 11, V), // Chiller (Australia)
    (0x23B87A6D, 0, V), // Spelunker (FMG pirate)
    (0x248566A7, 2, V), // Total Recall (USA)
    (0x2705EAEB, 234, H), // Maxi 15 (USA)
    (0x2C163614, 0, V), // Challenger (FMG pirate)
    (0x2E326A1D, 206, V), // R.B.I. Baseball (USA, unlicensed)
    (0x2F52BBE0, 148, H), // Mahjong Trap - Si Cuan Ma Que - Zhi Fu Pian (Taiwan)
    (0x313615FB, 3, V), // Seicross (FMG pirate)
    (0x343C7BB0, 148, V), // Tetris (USA, Tengen)
    (0x345D3A1A, 11, V), // Castle of Deceit (USA)
    (0x36CA3102, 4, F), // Rocman X (Asia, English title)
    (0x38810A91, 0, V), // Mach Rider (Japan, USA, rev. A)
    (0x3C5C81D4, 206, V), // R.B.I. Baseball (USA)
    (0x3C7E38F5, 11, V), // Master Chu and the Drunkard Hu (USA)
    (0x404B2E8B, 4, F), // Rad Racer II (USA)
    (0x41496EBD, 0, V), // Astro Robo SASA (FMG pirate)
    (0x419461D0, 2, V), // Super Cars (USA)
    (0x43287E79, 0, V), // Bokosuka Wars (FMG pirate)
    (0x48239B42, 79, H), // Mahjong Companion (Japan, Hacker)
    (0x484B03DB, 0, V), // Dough Boy (FMG pirate)
    (0x4D825E11, 0, V), // Volguard II (FMG pirate)
    (0x4E7729FF, 114, H), // Super Donkey Kong (Asia)
    (0x4E7A6181, 3, V), // Shui Guo Li (China, pirate?)
    (0x4F9BF9BC, 43, V), // Super Mario Bros. 2 (YS-612)
    (0x543C6EDE, 0, H), // Duck (Asia)
    (0x55773880, 2, V), // The Adventures of Gilligan's Island (USA)
    (0x5800BE2D, 206, H), // Toobin' (USA)
    (0x59977A46, 0, V), // Mach Rider (Japan, USA)
    (0x5B4C6146, 206, V), // Family Boxing (Japan)
    (0x5BB62688, 206, V), // Ring King (USA)
    (0x5CAA3E61, 144, V), // Death Race (USA)
    (0x5E36D3BE, 113, H), // 6 in 1 (Australia)
    (0x60E563F1, 2, V), // Tatakai no Banka (Japan, rev. A)
    (0x637FE65C, 79, V), // Krazy Kreatures (USA, v1.1)
    (0x6BEA1235, 4, H), // Yong Zhe Dou E Long VI (China, bad?)
    (0x6C71FEAE, 45, H), // Kunio 8 in 1
    (0x6E149729, 189, H), // Master Fighter II (Asia, alt)
    (0x75C94DE2, 0, V), // Spartan X (FMG pirate)
    (0x780F9F28, 0, V), // Sqoon (FMG pirate)
    (0x78EB1CFF, 3, V), // Ikinari Musician (FMG pirate)
    (0x833458EF, 0, V), // Gyrodine (FMG pirate)
    (0x886B5BD3, 3, V), // GeGeGe no Kitarou - Youkai Daimakyou (FMG pirate)
    (0x892434DD, 71, V), // The Ultimate Stuntman (USA)
    (0x8DEDEA07, 3, V), // Shui Guo Li (China, pirate? alt)
    (0x8EAB381C, 79, V), // Deathbots (USA, v1.1)
    (0x92A3D007, 34, V), // Impossible Mission-II (USA)
    (0x96DFC776, 206, V), // R.B.I. Baseball 2 (USA)
    (0x98C1CD4B, 192, H), // Ying Lie Qun Xia Zhuan (China)
    (0x9B506A48, 0, H), // Wrecking Crew (World)
    (0xA08D7CA9, 0, V), // Soccer (FMG pirate)
    (0xA74325EF, 3, V), // Nagagutsu o Haita Neko - Sekai Isshuu 80-nichi Daibouken (FMG pirate)
    (0xA8E39EC6, 0, V), // Mach Rider (FMG pirate)
    (0xA8F5C2AB, 206, V), // Vindicators (USA)
    (0xAE854CEF, 74, H), // Jia A Fung Yun (China)
    (0xB19A55DD, 64, H), // Road Runner (USA)
    (0xB5D28EA2, 3, V), // Mystery Quest (USA)
    (0xB6A727FA, 79, H), // Papillon (Asia)
    (0xB6D2D300, 0, V), // Ms. Pac-Man (USA, Namco)
    (0xB80192B7, 2, V), // Jimmy Connors Tennis (Europe)
    (0xB9B4D9E0, 118, H), // NES Play Action Football (USA)
    (0xBAAAE9E8, 0, V), // Hydlide Special (FMG pirate)
    (0xBB473A41, 3, V), // Hokuto no Ken (FMG pirate)
    (0xBD1A6751, 0, V), // Dig Dug II (FMG pirate)
    (0xBD29178A, 79, H), // Dudes with Attitude (USA)
    (0xBDE3AE9B, 66, V), // Doraemon (Japan)
    (0xBDE7A7B5, 79, V), // Rad Racket - Deluxe Tennis II (USA)
    (0xBEE54426, 79, V), // Deathbots (USA)
    (0xC0B23520, 3, V), // Q*bert (USA)
    (0xC2730C30, 34, H), // Deadly Towers (USA)
    (0xC47EFC0E, 79, H), // Trolls on Treasure Island (USA)
    (0xC6C2EDB5, 1, H), // Magic Johnson's Fast Break (USA)
    (0xC7197FB1, 3, H), // Spy Hunter (USA)
    (0xC9EE15A7, 3, V), // Aladdin III (Asia)
    (0xCBAD8B09, 0, V), // Baltron (FMG pirate)
    (0xCBF4366F, 158, H), // Alien Syndrome (USA)
    (0xCC868D4E, 149, H), // Taiwan Mahjong - Tai Wan Ma Que 16 (Taiwan, alt)
    (0xCD50A092, 206, F), // Gauntlet (USA, unlicensed)
    (0xCE94F92F, 0, V), // Geimos (FMG pirate)
    (0xD153CAF6, 2, V), // Swords and Serpents (Europe)
    (0xD201EDCE, 148, H), // AV Hanafuda Club (Japan)
    (0xD20BB617, 118, H), // Goal! 2 (Europe)
    (0xD74B2719, 3, V), // Super Team Games (USA)
    (0xDA430FB3, 148, H), // AV Soccer (Japan)
    (0xDD29FD59, 206, H), // Family Mahjong II - Shanghai e no Michi (Japan)
    (0xDD4D9A62, 209, H), // Shin Samurai Spirits 2 - Haoumaru Jigoku Hen (China)
    (0xDDCFB058, 121, H), // Street Fighter Zero 2 '97 (Asia)
    (0xDFEB7E98, 3, V), // Dian Shi Ma Li (China, pirate)
    (0xE1526228, 206, V), // Ki no Bouken - The Quest of Ki (Japan)
    (0xE57E5384, 0, V), // Mach Rider (Europe)
    (0xE6DF6616, 87, V), // The Goonies (Japan)
    (0xE73E7260, 206, V), // Pac-Mania (USA)
    (0xEB61133B, 3, H), // Puzznic (USA)
    (0xEB9960EE, 3, V), // Destination Earthstar (USA)
    (0xF05870D5, 79, V), // Mermaids of Atlantis - The Riddle of the Magic Bubble (USA)
    (0xF2594374, 4, H), // Matendouji (Japan)
    (0xF304F1B9, 2, V), // Archon (USA)
    (0xF46EF39A, 37, H), // Super Mario Bros. / Tetris / Nintendo World Cup (Europe, rev. A)
    (0xF6E2BD6E, 3, V), // Meikyuu Kumikyoku - Milon no Daibouken (FMG pirate)
    (0xF92BE3EC, 64, H), // Rolling Thunder (USA)
    (0xF9443A53, 3, H), // TwinBee (FMG pirate)
    (0xFD8D6C75, 2, V), // Loopz (USA)
    (0xFEBF5DC1, 0, V), // Onyanko Town (FMG pirate)
];

pub fn find(crc: u32) -> Option<(u16, Mirroring)> {
    let index = CORRECTIONS.binary_search_by_key(&crc, |row| row.0).ok()?;
    let (_, mapper, mirroring) = CORRECTIONS[index];
    Some((mapper, mirroring))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_in_order() {
        assert!(CORRECTIONS.is_sorted_by(|a, b| a.0 < b.0));
        // Gauntlet by Tengen
        assert_eq!(find(0xCD50_A092), Some((206, F)));
        assert_eq!(find(0), None);
    }
}
