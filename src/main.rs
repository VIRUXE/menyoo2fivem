mod ymap;

use clap::Parser;
use std::fs;
use std::path::PathBuf;
use anyhow::{Context, Result};
use roxmltree::Document;
use std::f32::consts::PI;

#[derive(Parser)]
#[command(name = "menyoo2fivem")]
#[command(about = "Converts Menyoo Spooner XML files to FiveM resources (Binary YMAPs)")]
struct Cli {
    /// Path to the Menyoo XML file
    #[arg(short, long)]
    input: PathBuf,

    /// Name of the output FiveM resource
    #[arg(short, long, default_value = "menyoo_map")]
    output: PathBuf,
}

struct EntityDef {
    handle: String,
    model_hash: String,
    hash_name: String,
    dynamic: bool,
    x: f32, y: f32, z: f32,
    pitch: f32, roll: f32, yaw: f32,
    is_attached: bool,
    attached_to: String,
    bone_index: i32,
    attach_x: f32, attach_y: f32, attach_z: f32,
    attach_pitch: f32, attach_roll: f32, attach_yaw: f32,
    is_vehicle: bool,
}

fn parse_text(node: &roxmltree::Node, tag: &str) -> Option<String> {
    node.children().find(|n| n.has_tag_name(tag)).and_then(|n| n.text().map(|s| s.to_string()))
}

fn parse_f32(node: &roxmltree::Node, tag: &str) -> f32 {
    parse_text(node, tag).unwrap_or_else(|| "0.0".to_string()).parse().unwrap_or(0.0)
}

fn parse_bool(node: &roxmltree::Node, tag: &str) -> bool {
    parse_text(node, tag).unwrap_or_else(|| "false".to_string()) == "true"
}

fn euler_to_quat(pitch: f32, roll: f32, yaw: f32) -> (f32, f32, f32, f32) {
    let p = pitch * PI / 180.0;
    let r = roll * PI / 180.0;
    let y = yaw * PI / 180.0;

    let sp = (p * 0.5).sin();
    let cp = (p * 0.5).cos();
    let sr = (r * 0.5).sin();
    let cr = (r * 0.5).cos();
    let sy = (y * 0.5).sin();
    let cy = (y * 0.5).cos();

    let qw = cr * cp * cy + sr * sp * sy;
    let qx = sr * cp * cy - cr * sp * sy;
    let qy = cr * sp * cy + sr * cp * sy;
    let qz = cr * cp * sy - sr * sp * cy;

    (qx, qy, qz, qw)
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    
    println!("Reading {}...", cli.input.display());
    let mut text = fs::read_to_string(&cli.input).context("Failed to read input file")?;
    
    if let Some(start) = text.find("<?xml") {
        if let Some(end) = text[start..].find("?>") {
            text.replace_range(start..start + end + 2, "");
        }
    }
    
    let doc = Document::parse(&text).context("Failed to parse XML")?;
    
    let mut entities = Vec::new();
    let root = doc.root_element();
    let is_map = root.has_tag_name("SpoonerPlacements");

    if is_map {
        for placement in root.children().filter(|n| n.has_tag_name("Placement")) {
            entities.push(parse_entity(&placement, false));
        }
    } else if root.has_tag_name("Vehicle") {
        let veh = parse_entity(&root, true);
        entities.push(veh);
        
        if let Some(attachments) = root.children().find(|n| n.has_tag_name("SpoonerAttachments")) {
            for attachment in attachments.children().filter(|n| n.has_tag_name("Attachment")) {
                entities.push(parse_entity(&attachment, false));
            }
        }
    } else {
        anyhow::bail!("Unsupported root element: {}", root.tag_name().name());
    }

    println!("Parsed {} entities.", entities.len());

    fs::create_dir_all(cli.output.join("stream")).context("Failed to create output directory")?;
    let resource_name = cli.output.file_name().unwrap_or_default().to_string_lossy();

    if is_map {
        println!("Generating NATIVE Binary YMAP format...");
        
        let mut bin_entities = Vec::new();
        for ent in &entities {
            let (qx, qy, qz, qw) = euler_to_quat(ent.pitch, ent.roll, ent.yaw);
            bin_entities.push(ymap::Entity {
                hash_name: ent.hash_name.clone(),
                model_hash: ent.model_hash.clone(),
                x: ent.x, y: ent.y, z: ent.z,
                qx, qy, qz, qw,
                dynamic: ent.dynamic,
            });
        }
        
        let ymap_path = cli.output.join("stream").join(format!("{}.ymap", resource_name));
        ymap::generate_ymap_binary(&ymap_path, &resource_name, &bin_entities)?;

        let manifest = format!("fx_version 'cerulean'\ngame 'gta5'\n\ndescription 'Map converted natively from Menyoo'\nversion '1.0.0'\n\nthis_is_a_map 'yes'\n");
        fs::write(cli.output.join("fxmanifest.lua"), manifest)?;
        
        println!("Binary YMAP successfully generated at {}!", ymap_path.display());

    } else {
        println!("Generating Client Lua spawner (dynamic attachments detected)...");

        let manifest = "fx_version 'cerulean'\ngame 'gta5'\n\ndescription 'Vehicle Spawner converted from Menyoo'\nversion '1.0.0'\n\nclient_script 'client.lua'\n";
        fs::write(cli.output.join("fxmanifest.lua"), manifest)?;

        let mut lua = String::new();
        lua.push_str("local spawnedEntities = {}\n\n");
        lua.push_str("Citizen.CreateThread(function()\n");
        
        for (i, ent) in entities.iter().enumerate() {
            let hash = if ent.model_hash.starts_with("0x") {
                ent.model_hash.clone()
            } else {
                format!("{}", ent.model_hash)
            };
            
            lua.push_str(&format!("    -- Entity {}\n", i));
            
            if hash.starts_with("0x") || hash.parse::<i64>().is_ok() {
                lua.push_str(&format!("    local modelHash = {}\n", hash));
            } else {
                lua.push_str(&format!("    local modelHash = GetHashKey(\"{}\")\n", hash));
            }
            
            lua.push_str("    RequestModel(modelHash)\n");
            lua.push_str("    local timeout = GetGameTimer() + 5000\n");
            lua.push_str("    while not HasModelLoaded(modelHash) and GetGameTimer() < timeout do Wait(0) end\n");
            lua.push_str("    if HasModelLoaded(modelHash) then\n");
            
            if ent.is_vehicle {
                lua.push_str(&format!("        local ent = CreateVehicle(modelHash, {:.3}, {:.3}, {:.3}, {:.3}, false, false)\n", ent.x, ent.y, ent.z, ent.yaw));
            } else {
                lua.push_str(&format!("        local ent = CreateObjectNoOffset(modelHash, {:.3}, {:.3}, {:.3}, false, false, false)\n", ent.x, ent.y, ent.z));
                if !ent.is_attached {
                    lua.push_str(&format!("        SetEntityRotation(ent, {:.3}, {:.3}, {:.3}, 2, true)\n", ent.pitch, ent.roll, ent.yaw));
                }
                lua.push_str("        FreezeEntityPosition(ent, true)\n");
            }
            lua.push_str(&format!("        spawnedEntities[\"{}\"] = ent\n", ent.handle));
            
            if ent.is_attached && !ent.attached_to.is_empty() {
                lua.push_str(&format!("        if spawnedEntities[\"{}\"] then\n", ent.attached_to));
                lua.push_str(&format!("            AttachEntityToEntity(ent, spawnedEntities[\"{}\"], {}, {:.3}, {:.3}, {:.3}, {:.3}, {:.3}, {:.3}, false, false, false, false, 2, true)\n",
                    ent.attached_to, ent.bone_index,
                    ent.attach_x, ent.attach_y, ent.attach_z,
                    ent.attach_pitch, ent.attach_roll, ent.attach_yaw));
                lua.push_str("        end\n");
            }
            lua.push_str("        SetModelAsNoLongerNeeded(modelHash)\n");
            lua.push_str("    end\n\n");

            if i % 100 == 0 && i > 0 {
                lua.push_str("    Wait(0)\n\n");
            }
        }
        
        lua.push_str("end)\n\n");
        
        lua.push_str("AddEventHandler('onResourceStop', function(resourceName)\n");
        lua.push_str("    if GetCurrentResourceName() == resourceName then\n");
        lua.push_str("        for k, ent in pairs(spawnedEntities) do\n");
        lua.push_str("            DeleteEntity(ent)\n");
        lua.push_str("        end\n");
        lua.push_str("    end\n");
        lua.push_str("end)\n");

        fs::write(cli.output.join("client.lua"), lua)?;
        println!("Resource successfully generated at {}", cli.output.display());
    }

    Ok(())
}

fn parse_entity(node: &roxmltree::Node, is_vehicle: bool) -> EntityDef {
    let mut ent = EntityDef {
        handle: parse_text(node, "InitialHandle").unwrap_or_else(|| "0".to_string()),
        model_hash: parse_text(node, "ModelHash").unwrap_or_else(|| "0".to_string()),
        hash_name: parse_text(node, "HashName").unwrap_or_default(),
        dynamic: parse_bool(node, "Dynamic"),
        x: 0.0, y: 0.0, z: 0.0, pitch: 0.0, roll: 0.0, yaw: 0.0,
        is_attached: false, attached_to: String::new(), bone_index: 0,
        attach_x: 0.0, attach_y: 0.0, attach_z: 0.0,
        attach_pitch: 0.0, attach_roll: 0.0, attach_yaw: 0.0,
        is_vehicle
    };

    if let Some(pos_rot) = node.children().find(|n| n.has_tag_name("PositionRotation")) {
        ent.x = parse_f32(&pos_rot, "X");
        ent.y = parse_f32(&pos_rot, "Y");
        ent.z = parse_f32(&pos_rot, "Z");
        ent.pitch = parse_f32(&pos_rot, "Pitch");
        ent.roll = parse_f32(&pos_rot, "Roll");
        ent.yaw = parse_f32(&pos_rot, "Yaw");
    }

    if let Some(attach) = node.children().find(|n| n.has_tag_name("Attachment")) {
        if attach.attribute("isAttached") == Some("true") {
            ent.is_attached = true;
            ent.attached_to = parse_text(&attach, "AttachedTo").unwrap_or_default();
            ent.bone_index = parse_text(&attach, "BoneIndex").unwrap_or_else(|| "0".to_string()).parse().unwrap_or(0);
            ent.attach_x = parse_f32(&attach, "X");
            ent.attach_y = parse_f32(&attach, "Y");
            ent.attach_z = parse_f32(&attach, "Z");
            ent.attach_pitch = parse_f32(&attach, "Pitch");
            ent.attach_roll = parse_f32(&attach, "Roll");
            ent.attach_yaw = parse_f32(&attach, "Yaw");
        }
    }

    ent
}
