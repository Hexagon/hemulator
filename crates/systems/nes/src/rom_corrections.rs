//! Dumps whose headers are often wrong: the CRC of the program and the patterns, and the
//! mapper and the nametables that they need. From the public game database of Mesen,
//! which is made from NesCartDB and the lists of Nestopia and NewRisingSun.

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
    (0x00837960, 4, H), // King's Quest V (U)
    (0x00E95D86, 2, V), // Jimmy Connor's Tennis (U)
    (0x04A6B46D, 0, V), // Duck Hunt (JUE)
    (0x0554394F, 79, V), // Metal Fighter (U)
    (0x0809E07E, 2, V), // Daiva - Imperial of Nirsartia (J)
    (0x090568DF, 0, V), // Wild Gunman (U)
    (0x094E153D, 0, V), // Hyper Olympic (J)
    (0x0BAA5AB6, 0, V), // Gomoku Narabe (J)
    (0x0C7A7B3E, 0, V), // Obake no Q Tarou - Wanwan Panic (J)
    (0x0D98DB53, 114, H), // Pocahontas
    (0x0E30EAC6, 3, H), // Arkanoid (J)
    (0x0F263E59, 0, V), // Duck Hunt (JUE)
    (0x0FFDE258, 206, H), // Fantasy Zone (U)
    (0x11D08CC6, 11, V), // Metal Fighter (U)
    (0x1306EE62, 90, H), // Aladdin (E)
    (0x1356F6A6, 4, V), // Cattou Ninden Teyandee (J)
    (0x139EB5B5, 206, H), // Indiana Jones and the Temple of Doom (Tengen) (U)
    (0x14B3D977, 3, V), // City Connection (J)
    (0x15C43F78, 3, V), // Jajamaru no Dai Bouken (J)
    (0x1771EA8F, 3, V), // Athletic World (U)
    (0x1A39343C, 0, V), // Circus Charlie
    (0x1B0909AB, 3, V), // Star Soldier (J)
    (0x1B71CCDB, 4, H), // Gauntlet 2 (U)
    (0x1D0F4D6B, 2, V), // Black Bass USA, The (U)
    (0x1D41CC8C, 3, V), // Gyruss (U)
    (0x1D62F13F, 0, V), // Othello (HES)
    (0x1FE4E64A, 1, H), // Dr Blario (Dr Mario Hack)
    (0x2194BB29, 159, H), // Dragon Ball Z - Kyoushuu! Saiya Jin (J)
    (0x22A228BD, 3, H), // Tiger-Heli (J)
    (0x231BC76E, 11, V), // Chiller (HES)
    (0x23B87A6D, 0, V), // Spelunker (J)
    (0x24673747, 3, V), // Dynamite Bowl (J)
    (0x248566A7, 2, V), // Total Recall (U)
    (0x25519E6E, 148, V), // Pyramid (U) (Sachen-Hacker)
    (0x2705EAEB, 234, H), // Maxi 15 (U)
    (0x2721E7B3, 0, V), // Balloon Fight (JU)
    (0x2772F17C, 3, V), // Flipull - An Exciting Cube Game (J)
    (0x27B9CBAB, 159, H), // Dragon Ball Z - Kyoushuu! Saiya Jin (J)
    (0x2C163614, 0, V), // Challenger (J)
    (0x2C4E59FD, 0, V), // Spy Vs Spy (U)
    (0x2E326A1D, 206, V), // RBI Baseball (Unl) (U)
    (0x2F462388, 2, V), // Chuugoku Senseijutsu (J)
    (0x2F52BBE0, 148, H), // Shisen Mahjang - Seifuku Hen (Uniform Edition) (Joy Van)
    (0x313615FB, 3, V), // Seicross (J)
    (0x343C7BB0, 148, V), // Tetris (Unl) (U)
    (0x345D3A1A, 11, V), // Castle of Deceit (U)
    (0x357B18FD, 0, V), // Circus Charlie (J)
    (0x36CA3102, 4, F), // Rocman X
    (0x3784AFA0, 0, V), // Championship Lode Runner (J)
    (0x38810A91, 0, V), // Mach Rider (JU)
    (0x3C5C81D4, 206, V), // RBI Baseball (U)
    (0x3C7E38F5, 11, V), // Master Chu & The Drunkard Hu (U)
    (0x3CBCFC54, 5, H), // Demo Boy 2
    (0x3DD3BA1E, 2, H), // Senjou no Ookami (J)
    (0x404B2E8B, 4, F), // Rad Racer 2 (U)
    (0x41496EBD, 0, V), // Astro Robo Sasa (J)
    (0x419461D0, 2, V), // Super Cars (U)
    (0x43287E79, 0, V), // Bokosuka Wars (J)
    (0x45A9C9A7, 3, V), // Kanshakudama Nage Kantarou no Toukaidou Gojuusan Tsugi (J)
    (0x4638FE34, 0, V), // Tennis (JU)
    (0x477A478D, 148, H), // AV Poker
    (0x48239B42, 79, H), // Mahjong Companion
    (0x4833A958, 206, V), // Wagan Land (J)
    (0x484B03DB, 0, V), // Dough Boy (J)
    (0x49023CEA, 0, V), // Baltron (J)
    (0x49AF5921, 0, H), // DIGDUG
    (0x4D2C4C89, 0, H), // Architect (Dr. PC Jr.) (Chinese)
    (0x4D7D896C, 0, V), // Pro Action Replay (No Cart Present) (U)
    (0x4D825E11, 0, V), // Volguard II
    (0x4E7729FF, 114, H), // Super Donkey Kong
    (0x4E7A6181, 3, V), // Shui Guo Li
    (0x4F9BF9BC, 43, V), // Super Mario Bros 2 (LF36) (J)
    (0x51EF1F93, 0, V), // Motor (Excitebike Hack)
    (0x543C6EDE, 0, H), // Duck
    (0x55773880, 2, V), // Gilligan's Island (U)
    (0x5581E835, 0, H), // Popeye (JU) (PRG 0)
    (0x55E17B4E, 0, V), // Yie Ar Kung-Fu (V1.4) (J)
    (0x565B1BDB, 0, H), // Golf (E)
    (0x5800BE2D, 206, H), // Toobin (U)
    (0x59977A46, 0, V), // Mach Rider (JU)
    (0x5B4C6146, 206, V), // Family Boxing (J)
    (0x5BB62688, 206, V), // Ring King (U)
    (0x5BC3F47D, 2, V), // Double Dribble (U) (PRG 0)
    (0x5C9063E0, 0, H), // Golf (JU)
    (0x5CAA3E61, 144, V), // Death Race (U)
    (0x5D044347, 0, V), // Mach Rider (JU)
    (0x5E36D3BE, 113, H), // HES 6-in-1 (A)
    (0x5E5723F4, 2, V), // Faxanadu (J)
    (0x60E563F1, 2, V), // Tatakai no Banka (Trojan) (J)
    (0x6175B9A0, 235, H), // 150-in-1
    (0x62B90A0C, 66, V), // Doraemon (Bad CHR 62b90a0c)
    (0x6332E4CA, 11, V), // Chiller (U)
    (0x637FE65C, 79, V), // Krazy Kreatures (U)
    (0x68AFEF5F, 148, V), // Bubble Bath Babes (UE)
    (0x6BEA1235, 4, H), // Yong Zhe Dou E Long - Dragon Quest 6
    (0x6BF61CB5, 0, V), // Donkey Kong Jr. (JU)
    (0x6C040686, 232, V), // Quattro Adventure (Aladdin) (U)
    (0x6C71FEAE, 45, H), // Kunio 8-in-1
    (0x6E149729, 189, H), // Master Fighter 2
    (0x6F365E7B, 2, H), // Fantasy Zone (J)
    (0x703E1948, 3, V), // Donkey Kong Classics (U)
    (0x744C93AE, 0, V), // Family Computer - Othello (J)
    (0x759A01DA, 1, V), // Deep Dungeon 4 - Kuro no Youjutsushi (J)
    (0x75C94DE2, 0, V), // Spartan X (J)
    (0x780F9F28, 0, V), // Sqoon (J)
    (0x78EB1CFF, 3, V), // Ikinari Musician (J)
    (0x7BF1957F, 0, V), // Chou Jikuu Yousai - Macross (J)
    (0x7FEDC0D7, 0, V), // Millipede (J)
    (0x823AFD95, 2, V), // Magic Block
    (0x833458EF, 0, V), // Gyrodine (J)
    (0x83431081, 2, V), // Flying Hero (J)
    (0x83F47FB3, 3, V), // Tai Wan Ma Que 16 (Mahjong 16)
    (0x84D0E294, 0, V), // Pachi Com (J)
    (0x85D79AB2, 0, V), // Bomberman (J)
    (0x863EE598, 0, V), // Lode Runner (J)
    (0x87883E16, 0, V), // Karateka (J)
    (0x886B5BD3, 3, V), // Gegege no Kitarou - Youkai Dai Makyou (J)
    (0x892434DD, 71, V), // Ultimate Stuntman (U)
    (0x8CEFAF82, 0, H), // Facemaker (Dr. PC. Jr.) (Chinese)
    (0x8DEDEA07, 3, V), // Shui Guo Li
    (0x8EAB381C, 79, V), // Deathbots (U)
    (0x8FA53D20, 0, V), // Donkey Kong Jr. Math (U)
    (0x90E477DD, 0, V), // Mario Spy Vs Spy (Hack)
    (0x92A3D007, 34, V), // Impossible Mission 2 (U)
    (0x952F4A23, 0, V), // Mario Bros (JU)
    (0x96DFC776, 206, V), // RBI Baseball 2 (U)
    (0x98087E4D, 3, V), // Hayauchi Super Igo (J)
    (0x98C1CD4B, 192, H), // Ying Lie Qun Xia Zhuan (Chinese)
    (0x9B506A48, 0, H), // Wrecking Crew (JUE)
    (0x9BF47143, 0, V), // Star Force (J)
    (0x9C07FFBE, 0, V), // Ikki (J)
    (0x9DA2A676, 0, V), // Excitebike (JU)
    (0xA08D7CA9, 0, V), // Soccer (JU)
    (0xA16AB939, 2, V), // Tsuri Kichi Sanpei - Blue Marlin Hen (J)
    (0xA3D25DA6, 2, V), // Shufflepuck Cafe (J)
    (0xA62B79E1, 79, H), // Side Winder (HES)
    (0xA74325EF, 3, V), // Nagagutsu wo Haita Neko - Sekai Isshuu 80 Nichi Dai Bouken (J)
    (0xA8E39EC6, 0, V), // Mach Rider (JU)
    (0xA8F5C2AB, 206, V), // Vindicators (U)
    (0xABB2F974, 241, V), // Study and Game 32-in-1
    (0xAD66557F, 206, V), // Hi-Game 1999 - Rayban the Third
    (0xADA1B12F, 148, H), // Hot Slot (UE)
    (0xAE854CEF, 74, H), // Jia A Fung Yun (Chinese)
    (0xB0E19418, 0, V), // Donkey Kong (JU)
    (0xB157C806, 0, V), // Hyper Sports (J)
    (0xB166DAC9, 0, V), // Raid on Bungeling Bay (U)
    (0xB19A55DD, 64, H), // Road Runner (U)
    (0xB397EDBC, 0, V), // Kinnikuman - Muscle Tag Match (J)
    (0xB5D28EA2, 3, V), // Mystery Quest (U)
    (0xB6A727FA, 79, H), // Papillion
    (0xB6D2D300, 0, V), // Ms Pac-Man (Namco) (U)
    (0xB80192B7, 2, V), // Jimmy Connor's Tennis (E)
    (0xB9B4D9E0, 118, H), // NES Play Action Football (U)
    (0xB9E2AA77, 0, V), // Pooyan (J)
    (0xB9FD16E1, 3, V), // Mari - Ayami - Luka no AV Poker (Pu Nu Jing Ling)
    (0xBAAAE9E8, 0, V), // Hydlide Special (J)
    (0xBB473A41, 3, V), // Hokuto no Ken (J)
    (0xBD1A6751, 0, V), // Dig Dug II (J)
    (0xBD29178A, 79, H), // Dudes With Attitude (U)
    (0xBD4BA343, 0, V), // Gold (JU)
    (0xBDE3AE9B, 66, V), // Doraemon World 3 (Doraemon Hack)
    (0xBDE7A7B5, 79, V), // Rad Racket - Deluxe Tennis 2 (U)
    (0xBE8A744D, 0, H), // Ninja Kun (J)
    (0xBEE54426, 79, V), // Deathbots (U)
    (0xC0B23520, 3, V), // Q-bert (U)
    (0xC2730C30, 34, H), // Deadly Towers (U)
    (0xC47EFC0E, 79, H), // Trolls on Treasure Island (U)
    (0xC4C3949A, 0, H), // Mario Bros (PC10)
    (0xC58EEA57, 3, V), // Shisen Mahjang - Seifuku Hen (Regular Edition) (Joy Van)
    (0xC6C2EDB5, 1, H), // FC3038A
    (0xC7197FB1, 3, H), // Spy Hunter (U)
    (0xC86E8963, 2, V), // Space Harrier (J)
    (0xC96CAF4D, 0, V), // Urban Champion (JU)
    (0xC9EE15A7, 3, V), // Aladdin 3
    (0xCBAD8B09, 0, V), // Baltron (J)
    (0xCBF4366F, 158, H), // Alien Syndrome (U)
    (0xCC868D4E, 149, H), // 16 Mahjang
    (0xCD50A092, 206, F), // Gauntlet (Unl) (U)
    (0xCE94F92F, 0, V), // Geimos (J)
    (0xD0C50F17, 210, V), // Splatter House - Wanpaku Graffiti (J)
    (0xD153CAF6, 2, V), // Swords and Serpents (E)
    (0xD201EDCE, 148, H), // AV (Card Game)
    (0xD20BB617, 118, H), // Goal! Two (E)
    (0xD4D9E21A, 0, H), // Tennis (JU)
    (0xD4E4AFCD, 3, V), // Kero Kero Keroppi no Dai Bouken (J)
    (0xD5E8D258, 0, H), // Arctic Tennis (Tennis Hack)
    (0xD6DA2A1E, 0, H), // Battle City (J)
    (0xD74B2719, 3, V), // Super Team Games (U)
    (0xDA430FB3, 148, H), // AV Soccer
    (0xDAE467A8, 0, V), // Penguin Kun Wars (J)
    (0xDD29FD59, 206, H), // Family Mahjong 2 - Shanghai Heno Michi (J)
    (0xDD4D9A62, 209, H), // Shin Samurai Spirits 2 - Haoumaru Jigoku Hen
    (0xDDCFB058, 121, H), // Street Fighter Alpha Zero 97
    (0xDFEB7E98, 3, V), // Dian Shi Ma Li (Mario Lottery)
    (0xE1526228, 206, V), // Quest of Ki, The (J)
    (0xE2C3F416, 0, V), // Nuts & Milk (J)
    (0xE57E5384, 0, V), // Mach Rider (E)
    (0xE6DF6616, 87, V), // Goonies, The (PC10)
    (0xE73E7260, 206, V), // Pacmania (U)
    (0xE9F16673, 148, H), // Peek-A-Boo Poker (UE)
    (0xEB61133B, 3, H), // Puzznic (U)
    (0xEB9960EE, 3, V), // Destination Earthstar (U)
    (0xEBD0644D, 3, V), // Master Chu & The Drunkard Hu (Joy Van)
    (0xF05870D5, 79, V), // Mermaids of Atlantis (U)
    (0xF2594374, 4, H), // FC4255C
    (0xF283CF58, 3, V), // Colorful Dragon (Sachen)
    (0xF304F1B9, 2, V), // Archon (U)
    (0xF41092D8, 0, H), // Pikachu Bros (Mario Bros Hack)
    (0xF46EF39A, 37, H), // 3-in-1 (E)
    (0xF6C7BE70, 0, V), // F-1 Race (J)
    (0xF6E2BD6E, 3, V), // Meikyuu Kumikyoku (J)
    (0xF732C8FD, 71, V), // Fantastic Adventures of Dizzy, The (Aladdin) (UE)
    (0xF92BE3EC, 64, H), // Rolling Thunder (U)
    (0xF9443A53, 3, H), // TwinBee
    (0xFA825D38, 0, V), // Popeye (JU) (PRG 0)
    (0xFD8D6C75, 2, V), // Loopz (U)
    (0xFEBF5DC1, 0, V), // Onyanko Town (J)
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
        // Donkey Kong Classics
        assert_eq!(find(0x703E_1948), Some((3, V)));
        assert_eq!(find(0), None);
    }
}
