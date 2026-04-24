use byteorder::{LittleEndian, WriteBytesExt};
use flate2::write::DeflateEncoder;
use flate2::Compression;
use std::io::Write;
use std::path::Path;

const SYS_BIN: &[u8] = include_bytes!("sys.bin");

fn get_flags_from_blocks(count: u32, size: u32) -> u32 {
    let mut flags = 0u32;
    let mut shift = 0;
    let mut s = size;
    while s > 0x200 {
        s >>= 1;
        shift += 1;
    }
    flags |= shift & 0xF;
    
    let mut c = count;
    flags |= (c & 0x1) << 4; c >>= 1;
    flags |= (c & 0x3) << 5; c >>= 2;
    flags |= (c & 0xF) << 7; c >>= 4;
    flags |= (c & 0x3F) << 11; c >>= 6;
    flags |= (c & 0x7F) << 17; c >>= 7;
    flags |= (c & 0x1) << 24; c >>= 1;
    flags |= (c & 0x1) << 25; c >>= 1;
    flags |= (c & 0x1) << 26; c >>= 1;
    flags |= (c & 0x1) << 27;
    flags
}

fn jenkins_hash(s: &str) -> u32 {
    let mut hash = 0u32;
    for c in s.bytes() {
        hash = hash.wrapping_add(c.to_ascii_lowercase() as u32);
        hash = hash.wrapping_add(hash << 10);
        hash ^= hash >> 6;
    }
    hash = hash.wrapping_add(hash << 3);
    hash ^= hash >> 11;
    hash = hash.wrapping_add(hash << 15);
    hash
}

pub struct Entity {
    pub hash_name: String,
    pub model_hash: String,
    pub x: f32, pub y: f32, pub z: f32,
    pub qx: f32, pub qy: f32, pub qz: f32, pub qw: f32,
    pub dynamic: bool,
}

pub fn generate_ymap_binary<P: AsRef<Path>>(path: P, name: &str, entities: &[Entity]) -> anyhow::Result<()> {
    // Load precompiled Meta dictionary (up to the start of Data Block 1)
    let mut sys = SYS_BIN[0..0x1890].to_vec();
    
    // Data Block 1: CMapData (512 bytes)
    let mut cmapdata = SYS_BIN[0x1890..0x1A90].to_vec(); 
    
    // Patch CMapData 'name' (offset 8)
    let name_hash = jenkins_hash(name);
    cmapdata[8..12].copy_from_slice(&name_hash.to_le_bytes());
    sys.extend_from_slice(&cmapdata);
    
    let block2_ptr = 0x50001A90u64; // Block 2 (Pointers) offset
    let num_entities = entities.len() as u32;
    let block2_len = num_entities * 8; // 8 bytes per MetaPOINTER
    
    let block3_ptr = block2_ptr + block2_len as u64; // CEntityDef array offset
    let block3_len = num_entities * 128; // 128 bytes per CEntityDef
    
    let block4_ptr = block3_ptr + block3_len as u64; // Strings
    let block4_len = 0u32;
    
    // Data Block 2: Array of MetaPOINTERs
    let mut pointers = Vec::new();
    for i in 0..num_entities {
        let ptr = block3_ptr + (i * 128) as u64;
        pointers.write_u64::<LittleEndian>(ptr).unwrap();
    }
    sys.extend_from_slice(&pointers);
    
    // Data Block 3: Array of CEntityDefs
    let mut ents_data = Vec::new();
    for ent in entities {
        let mut buf = vec![0u8; 128];
        
        let hash = if !ent.hash_name.is_empty() {
            jenkins_hash(&ent.hash_name)
        } else if ent.model_hash.starts_with("0x") {
            u32::from_str_radix(&ent.model_hash[2..], 16).unwrap_or(0)
        } else if let Ok(num) = ent.model_hash.parse::<i64>() {
            num as u32
        } else {
            jenkins_hash(&ent.model_hash)
        };
        
        // archetypeName (offset 8)
        buf[8..12].copy_from_slice(&hash.to_le_bytes());
        // flags (offset 12)
        let flags: u32 = if ent.dynamic { 1572864 } else { 1572865 };
        buf[12..16].copy_from_slice(&flags.to_le_bytes());
        // position (offset 32)
        buf[32..36].copy_from_slice(&ent.x.to_le_bytes());
        buf[36..40].copy_from_slice(&ent.y.to_le_bytes());
        buf[40..44].copy_from_slice(&ent.z.to_le_bytes());
        // rotation (offset 48)
        buf[48..52].copy_from_slice(&ent.qx.to_le_bytes());
        buf[52..56].copy_from_slice(&ent.qy.to_le_bytes());
        buf[56..60].copy_from_slice(&ent.qz.to_le_bytes());
        buf[60..64].copy_from_slice(&ent.qw.to_le_bytes());
        // scaleXY (offset 64)
        buf[64..68].copy_from_slice(&1.0f32.to_le_bytes());
        // scaleZ (offset 68)
        buf[68..72].copy_from_slice(&1.0f32.to_le_bytes());
        // parentIndex (offset 72)
        buf[72..76].copy_from_slice(&(-1i32).to_le_bytes());
        // lodDist (offset 76)
        buf[76..80].copy_from_slice(&200.0f32.to_le_bytes());
        // lodLevel (offset 84) -> LODTYPES_DEPTH_HD is usually 0
        // ambientOcclusionMultiplier (offset 112)
        buf[112..116].copy_from_slice(&255i32.to_le_bytes());
        // artificialAmbientOcclusion (offset 116)
        buf[116..120].copy_from_slice(&255i32.to_le_bytes());
        
        ents_data.extend_from_slice(&buf);
    }
    sys.extend_from_slice(&ents_data);
    
    // Write lengths and pointers back into the Meta header DataBlocks area (at 0x1850)
    // Overwrite DataBlock 2
    sys[0x1864..0x1868].copy_from_slice(&block2_len.to_le_bytes());
    sys[0x1868..0x1870].copy_from_slice(&block2_ptr.to_le_bytes());
    
    // Overwrite DataBlock 3
    sys[0x1874..0x1878].copy_from_slice(&block3_len.to_le_bytes());
    sys[0x1878..0x1880].copy_from_slice(&block3_ptr.to_le_bytes());
    
    // Overwrite DataBlock 4
    sys[0x1884..0x1888].copy_from_slice(&block4_len.to_le_bytes());
    sys[0x1888..0x1890].copy_from_slice(&block4_ptr.to_le_bytes());
    
    // Overwrite Entities array pointer in CMapData (offset 96)
    let mapdata_offset = 0x1890;
    if num_entities > 0 {
        sys[mapdata_offset + 96 .. mapdata_offset + 104].copy_from_slice(&block2_ptr.to_le_bytes()); // Pointer
        sys[mapdata_offset + 104 .. mapdata_offset + 106].copy_from_slice(&(num_entities as u16).to_le_bytes()); // Count1
        sys[mapdata_offset + 106 .. mapdata_offset + 108].copy_from_slice(&(num_entities as u16).to_le_bytes()); // Count2
    } else {
        sys[mapdata_offset + 96 .. mapdata_offset + 108].copy_from_slice(&[0u8; 12]);
    }
    
    // Now encode to RSC7!
    let mut out = std::fs::File::create(path)?;
    out.write_u32::<LittleEndian>(0x37435352)?; // RSC7
    out.write_u32::<LittleEndian>(2)?; // Version
    
    let total_size = sys.len() as u32;
    let mut page_size = 0x2000;
    while page_size < total_size { page_size *= 2; }
    let page_count = (total_size + page_size - 1) / page_size;
    let sys_flags = get_flags_from_blocks(page_count, page_size);
    let gfx_flags = 0;
    
    out.write_u32::<LittleEndian>(sys_flags)?;
    out.write_u32::<LittleEndian>(gfx_flags)?;
    
    let mut encoder = DeflateEncoder::new(&mut out, Compression::default());
    encoder.write_all(&sys)?;
    encoder.finish()?;
    
    Ok(())
}
