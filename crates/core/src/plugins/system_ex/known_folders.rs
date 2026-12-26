//! Windows の特別なフォルダー。
//!
//! `System.personalPath` などと同じく、利用者のデータのフォルダーの中に置く。

/// 名前と GUID。
const FOLDERS: [(&str, u128); 87] = [
    ("NetworkFolder", 0xd20beec4_5ca8_4905_ae3b_bf251ea09b53),
    ("ComputerFolder", 0x0ac0837c_bbf8_452a_850d_79d08e667ca7),
    ("InternetFolder", 0x4d9f7874_4e0c_4904_967b_40b0d20c3e4b),
    ("ControlPanelFolder", 0x82a74aeb_aeb4_465c_a014_d097ee346d63),
    ("PrintersFolder", 0x76fc4e2d_d6ad_4519_a663_37bd56068185),
    ("SyncManagerFolder", 0x43668bf8_c14e_49b2_97c9_747784d784b7),
    ("SyncSetupFolder", 0x0f214138_b1d3_4a90_bba9_27cbc0c5389a),
    ("ConflictFolder", 0x4bfefb45_347d_4006_a5be_ac0cb0567192),
    ("SyncResultsFolder", 0x289a9a43_be44_4057_a41b_587a76d7e7f9),
    ("RecycleBinFolder", 0xb7534046_3ecb_4c18_be4e_64cd4cb7d6ac),
    ("ConnectionsFolder", 0x6f0cd92b_2e97_45d1_88ff_b0d186b8dedd),
    ("Fonts", 0xfd228cb7_ae11_4ae3_864c_16f3910ab8fe),
    ("Desktop", 0xb4bfcc3a_db2c_424c_b029_7fe99a87c641),
    ("Startup", 0xb97d20bb_f46a_4c97_ba10_5e3608430854),
    ("Programs", 0xa77f5d77_2e2b_44c3_a6a2_aba601054a51),
    ("StartMenu", 0x625b53c3_ab48_4ec1_ba1f_a1ef4146fc19),
    ("Recent", 0xae50c081_ebd2_438a_8655_8a092e34987a),
    ("SendTo", 0x8983036c_27c0_404b_8f08_102d10dcfd74),
    ("Documents", 0xfdd39ad0_238f_46af_adb4_6c85480369c7),
    ("Favorites", 0x1777f761_68ad_4d8a_87bd_30b759fa33dd),
    ("NetHood", 0xc5abbf53_e17f_4121_8900_86626fc2c973),
    ("PrintHood", 0x9274bd8d_cfd1_41c3_b35e_b13f55a758f4),
    ("Templates", 0xa63293e8_664e_48db_a079_df759e0509f7),
    ("CommonStartup", 0x82a5ea35_d9cd_47c5_9629_e15d2f714e6e),
    ("CommonPrograms", 0x0139d44e_6afe_49f2_8690_3dafcae6ffb8),
    ("CommonStartMenu", 0xa4115719_d62e_491d_aa7c_e74b8be3b067),
    ("PublicDesktop", 0xc4aa340d_f20f_4863_afef_f87ef2e6ba25),
    ("ProgramData", 0x62ab5d82_fdc1_4dc3_a9dd_070d1d495d97),
    ("CommonTemplates", 0xb94237e7_57ac_4347_9151_b08c6c32d1f7),
    ("PublicDocuments", 0xed4824af_dce4_45a8_81e2_fc7965083634),
    ("RoamingAppData", 0x3eb685db_65f9_4cf6_a03a_e3ef65729f3d),
    ("LocalAppData", 0xf1b32785_6fba_4fcf_9d55_7b8e7f157091),
    ("LocalAppDataLow", 0xa520a1a4_1780_4ff6_bd18_167343c5af16),
    ("InternetCache", 0x352481e8_33be_4251_ba85_6007caedcf9d),
    ("Cookies", 0x2b0f765d_c0e9_4171_908e_08a611b84ff6),
    ("History", 0xd9dc8a3b_b784_432e_a781_5a1130a75963),
    ("System", 0x1ac14e77_02e7_4e5d_b744_2eb1ae5198b7),
    ("SystemX86", 0xd65231b0_b2f1_4857_a4ce_a8e7c6ea7d27),
    ("Windows", 0xf38bf404_1d43_42f2_9305_67de0b28fc23),
    ("Profile", 0x5e6c858f_0e22_4760_9afe_ea3317b67173),
    ("Pictures", 0x33e28130_4e1e_4676_835a_98395c3bc3bb),
    ("ProgramFilesX86", 0x7c5a40ef_a0fb_4bfc_874a_c0f2e0b9fa8e),
    ("ProgramFilesCommonX86", 0xde974d24_d9c6_4d3e_bf91_f4455120b917),
    ("ProgramFilesX64", 0x6d809377_6af0_444b_8957_a3773f02200e),
    ("ProgramFilesCommonX64", 0x6365d5a7_0f0d_45e5_87f6_0da56b6a4f7d),
    ("ProgramFiles", 0x905e63b6_c1bf_494e_b29c_65b732d3d21a),
    ("ProgramFilesCommon", 0xf7f1ed05_9f6d_47a2_aaae_29d317c6f066),
    ("AdminTools", 0x724ef170_a42d_4fef_9f26_b60e846fba4f),
    ("CommonAdminTools", 0xd0384e7d_bac3_4797_8f14_cba229b392b5),
    ("Music", 0x4bd8d571_6d19_48d3_be97_422220080e43),
    ("Videos", 0x18989b1d_99b5_455b_841c_ab7c74e4ddfc),
    ("PublicPictures", 0xb6ebfb86_6907_413c_9af7_4fc2abf07cc5),
    ("PublicMusic", 0x3214fab5_9757_4298_bb61_92a9deaa44ff),
    ("PublicVideos", 0x2400183a_6185_49fb_a2d8_4a392a602ba3),
    ("ResourceDir", 0x8ad10c31_2adb_4296_a8f7_e4701232c972),
    ("LocalizedResourcesDir", 0x2a00375e_224c_49de_b8d1_440df7ef3ddc),
    ("CommonOEMLinks", 0xc1bae2d0_10df_4334_bedd_7aa20b227a9d),
    ("CDBurning", 0x9e52ab10_f80d_49df_acb8_4330f5687855),
    ("UserProfiles", 0x0762d272_c50a_4bb0_a382_697dcd729b80),
    ("Playlists", 0xde92c1c7_837f_4f69_a3bb_86e631204a23),
    ("SamplePlaylists", 0x15ca69b3_30ee_49c1_ace1_6b5ec372afb5),
    ("SampleMusic", 0xb250c668_f57d_4ee1_a63c_290ee7d1aa1f),
    ("SamplePictures", 0xc4900540_2379_4c75_844b_64e6faf8716b),
    ("SampleVideos", 0x859ead94_2e85_48ad_a71a_0969cb56a6cd),
    ("PhotoAlbums", 0x69d2cf90_fc33_4fb7_9a0c_ebb0f0fcb43c),
    ("Public", 0xdfdf76a2_c82a_4d63_906a_5644ac457385),
    ("ChangeRemovePrograms", 0xdf7266ac_9274_4867_8d55_3bd661de872d),
    ("AppUpdates", 0xa305ce99_f527_492b_8b1a_7e76fa98d6e4),
    ("AddNewPrograms", 0xde61d971_5ebc_4f02_a3a9_6c82895e5c04),
    ("Downloads", 0x374de290_123f_4565_9164_39c4925e467b),
    ("PublicDownloads", 0x3d644c9b_1fb8_4f30_9b45_f670235f79c0),
    ("SavedSearches", 0x7d1d3a04_debb_4115_95cf_2f29da2920da),
    ("QuickLaunch", 0x52a4f021_7b75_48a9_9f6b_4b87a210bc8f),
    ("Contacts", 0x56784854_c6cb_462b_8169_88e350acb882),
    ("SidebarParts", 0xa75d362e_50fc_4fb7_ac2c_a8beaa314493),
    ("SidebarDefaultParts", 0x7b396e54_9ec5_4300_be0a_2482ebae1a26),
    ("PublicGameTasks", 0xdebf2536_e1a8_4c59_b6a2_414586476aea),
    ("GameTasks", 0x054fae61_4dd8_4787_80b6_090220c4b700),
    ("SavedGames", 0x4c5c32ff_bb9d_43b0_b5b4_2d72e54eaaa4),
    ("Games", 0xcac52c1a_b53d_4edc_92d7_6b2e8ac19434),
    ("SEARCH_MAPI", 0x98ec0e18_2098_4d44_8644_66979315a281),
    ("SEARCH_CSC", 0xee32e446_31ca_4aba_814f_a5ebd2fd6d5e),
    ("Links", 0xbfb9d5e0_c6a9_404c_b2b2_ae6db6af4968),
    ("UsersFiles", 0xf3ce0f7c_4901_4acc_8648_d5d44b04ef8f),
    ("SearchHome", 0x190337d1_b8ca_4121_a639_6d472d16972a),
    ("OriginalImages", 0x2c36c0aa_5812_4b87_bfd0_4cd0dfb19b39),
    ("Captures", 0xedc0fe71_98d8_4f4a_b920_c8dc133cb165),
];

/// 利用者のデータのフォルダーから見た場所。
fn location(name: &str) -> String {
    match name {
        "RoamingAppData" => "appdata".into(),
        "Captures" => "videos/captures".into(),
        _ => name.to_lowercase(),
    }
}

pub fn by_name(name: &str) -> Option<String> {
    let found = FOLDERS.iter().find(|(known, _)| *known == name);
    found.map(|(name, _)| location(name))
}

/// `guid` は、文字で書いたときと同じ順に並べた 16 バイト。
pub fn by_guid(guid: [u8; 16]) -> Option<String> {
    let guid = u128::from_be_bytes(guid);
    let found = FOLDERS.iter().find(|(_, known)| *known == guid);
    found.map(|(name, _)| location(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_folders() {
        let documents = 0xfdd39ad0_238f_46af_adb4_6c85480369c7_u128;
        assert_eq!(by_guid(documents.to_be_bytes()).as_deref(), Some("documents"));
        assert_eq!(by_name("RoamingAppData").as_deref(), Some("appdata"));
        assert_eq!(by_name("none"), None);
    }
}
