//! Chamadas ao jogo que **só podem rodar na game thread** (ProcessEvent, escritas, spawn).
//!
//! Toda função aqui é chamada de dentro de `hooks::run_on_game_thread` (diretamente ou via
//! `UeBridge::on_game_thread`). Nomes de classes, funções, parâmetros e offsets vêm do SDK
//! gerado (conferidos no dump); parâmetros são resolvidos pela reflexão do jogo em runtime.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use arcantia_protocol::{
    AvatarPreset, AvatarSlot, CharacterLook, CharacterOutfit, MAX_OUTFIT_SLOTS, OutfitPiece, Vec3,
};
use arcantia_sdk::types::{
    EAutoPossessAI, ESaveBlockReason, ESpawnActorCollisionHandlingMethod, FQuat, FRotator,
    FTransform, FVector,
};
use arcantia_sdk::ue::containers::TMAP_SIZE;
use arcantia_sdk::ue::{FName, UObjectBase};
use arcantia_sdk::{engine, gamescheduler, multifx2, phoenix, umg, weather};
use tracing::{debug, info};

use crate::game::{CreatedCharacter, server_gender};
use crate::sync::anim::{Clip, PuppetMotion, yaw_quat};
use crate::sync::loadout::{Loadout, SpellSlot};
use crate::ue::call::{
    CallFrame, RawArray, SoftPtrMap, UeString, read_fstring, read_name_name_map, read_u8_name_map,
};
use crate::ue::memory::{read_checked, write};
use crate::ue::{Engine, ObjectPtr, hooks};

/// Tamanho de `FScriptDelegate` (`FWeakObjectPtr` + `FName`).
const DELEGATE_SIZE: usize = 0x10;
/// Máximo de presets de clima lidos de `GetValidWeatherPresets`.
const MAX_WEATHER_PRESETS: i32 = 256;
/// Nome do "cadeado" de `Scheduler.StopTime` usado pelo ARCANTIA.
const TIME_LOCK_NAME: &str = "ARCANTIA";

/// `true`, solange alle Remote-Puppets, Besen, Reittiere und Zauberstäbe wegen einer laufenden
/// lokalen Cutscene (`ABiped_Player::InCinematic`) ausgeblendet bleiben müssen.
static CINEMATIC_HIDDEN: AtomicBool = AtomicBool::new(false);

pub(super) fn set_cinematic_hidden_flag(hidden: bool) {
    CINEMATIC_HIDDEN.store(hidden, Ordering::Release);
}

pub(super) fn is_cinematic_hidden() -> bool {
    CINEMATIC_HIDDEN.load(Ordering::Acquire)
}

thread_local! {
    /// Persistenter CallFrame auf der Game-Thread für `GetGearAppearanceFromGearIDs`
    /// (`ReturnValue` = `TMap<FName, FName>`). Niemals `.reset()` aufrufen, damit UE4s
    /// `TMap::operator=` den vorigen `TSparseArray`-Puffer im Spiel-Heap sauber freigibt!
    static TL_GEAR_APPEARANCE_FROM_IDS_FRAME: RefCell<Option<CallFrame>> = const { RefCell::new(None) };
    /// Persistenter CallFrame auf der Game-Thread für `GetEquippedGearAppearanceOverrideID`
    /// (`ReturnValue` = `FString`). Niemals `.reset()` aufrufen, damit UE4s `FString::operator=`
    /// den vorigen String-Puffer im Spiel-Heap sauber freigibt!
    static TL_GEAR_APPEARANCE_OVERRIDE_FRAME: RefCell<Option<CallFrame>> = const { RefCell::new(None) };
    /// Persistenter CallFrame auf der Game-Thread für `K2_GetComponentsByClass`
    /// (`ReturnValue` = `TArray<UActorComponent*>`). Niemals `.reset()` aufrufen, damit UE4s
    /// `TArray::operator=` den vorigen Array-Puffer im Spiel-Heap sauber freigibt!
    static TL_GET_COMPONENTS_BY_CLASS_FRAME: RefCell<Option<CallFrame>> = const { RefCell::new(None) };
}

pub(super) fn fvector(v: Vec3) -> FVector {
    FVector {
        x: v.x,
        y: v.y,
        z: v.z,
    }
}

pub(super) fn cdo(engine: &Engine, class_full: &str) -> Result<ObjectPtr> {
    engine
        .default_object(class_full)
        .with_context(|| format!("objeto padrão de {class_full} não encontrado"))
}

/// O que aplicar com `LoadLookFromArrays`.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct LookSpec {
    pub gender: u8,
    pub look: CharacterLook,
    pub outfit: Option<CharacterOutfit>,
}

/// Aplica o visual do servidor ao personagem local: grava corpo e peças no estado do jogo (a
/// memória da sessão; o save local está bloqueado) e manda recarregar. Assim o visual continua
/// valendo quando o jogo remonta o personagem, como numa troca de roupa.
pub(super) fn apply_look_now(engine: &Engine, actor: ObjectPtr, spec: &LookSpec) -> Result<()> {
    use arcantia_sdk::customizablecharacter::customizable_character_component as ccc;
    use phoenix::avatar_presets_manager::{FULL_NAME, functions};

    let manager = cdo(engine, FULL_NAME)?;
    let component = component_now(engine, actor, ccc::FULL_NAME)?;
    if component == 0 {
        bail!("personagem local sem CustomizableCharacterComponent");
    }

    let mut rig = engine.frame(&functions::SET_PLAYER_GENDER_RIG)?;
    rig.set::<u8>("NewGenderRig", spec.gender)?;
    // SAFETY: game thread; função estática chamada no CDO.
    unsafe { engine.invoke(manager, &mut rig) };
    let rig_ok = rig.get_bool("ReturnValue").unwrap_or(false);

    let mut definitions = SoftPtrMap::default();
    for preset in &spec.look.presets {
        // SAFETY: game thread (contrato do módulo).
        let name = unsafe { engine.make_name(&preset.name) }?;
        let mut find = engine.frame(&functions::GET_AVATAR_PRESET_DEFINITION)?;
        find.set("PresetName", name)?;
        // SAFETY: game thread; função estática chamada no CDO.
        unsafe { engine.invoke(manager, &mut find) };
        definitions.push(preset.slot.game_index(), find.raw("ReturnValue")?)?;
    }
    let mut id = engine.frame(&ccc::functions::GET_CHARACTER_ID)?;
    // SAFETY: game thread; o componente pertence ao ator vivo.
    unsafe { engine.invoke(component, &mut id) };
    let registry_id = id.get::<FName>("OutCharacterID")?;

    // Selbstvalidierender Gender-Fix auf `UCustomizableCharacterComponent` VOR `ReloadCharacter()`:
    // In Build 1.0.2206568 liegt `CharacterName` bei +0xd0, `Type` ("Player") bei +0xd8 und
    // `Gender` (`EGenderEnum`: 0 = Male, 1 = Female) bei +0xe0. Wir prüfen zuerst beide FNames,
    // damit niemals ein unverifiziertes Offset beschrieben wird, und rufen KEIN synchrones
    // `LoadFullBodyPreset(..., bForceSync=true)` dahinter auf.
    let mut ccc_gender_fixed = false;
    if let (Some(char_fname), Some(type_fname), Some(cur_gender)) = (
        read_checked::<FName>(component + 0xd0),
        read_checked::<FName>(component + 0xd8),
        read_checked::<u8>(component + 0xe0),
    ) && char_fname.comparison_index == registry_id.comparison_index
        && cur_gender <= 2
        // SAFETY: FName aus verifiziertem UCustomizableCharacterComponent.
        && (unsafe { engine.names.resolve(type_fname) }).as_deref() == Some("Player")
        && cur_gender != spec.gender
    {
        // SAFETY: game thread; Layout durch `CharacterName` + `Type == "Player"` bewiesen.
        unsafe { write::<u8>(component + 0xe0, spec.gender) };
        ccc_gender_fixed = true;
    }

    let mut save = engine.frame(&functions::SAVE_AVATAR_LOOK)?;
    save.set("RegistryId", registry_id)?;
    save.set_raw("AvatarPresetDefinitions", &definitions.as_tmap())?;
    let mut reload = engine.frame(&ccc::functions::RELOAD_CHARACTER)?;
    // SAFETY: game thread; `definitions` vive até o fim da chamada e o jogo só o lê
    // (referência constante). `ReloadCharacter()` lädt asynchron — niemals synchrones
    // `LoadFullBodyPreset(..., bForceSync=true)` dahinter auf dem lokalen `Biped_Player`
    // aufrufen (crasht sonst in `HogwartsLegacy.exe+0x2b03675`).
    unsafe {
        engine.invoke(manager, &mut save);
        engine.invoke(component, &mut reload);
    }

    info!(
        wanted = spec.gender,
        rig_ok,
        ccc_gender_fixed,
        ok = save.get_bool("ReturnValue").unwrap_or(false),
        presets = ?spec.look.presets.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
        "lokales Charakter-Aussehen & Geschlecht angewendet"
    );
    Ok(())
}

/// Veste um boneco com o visual de outro jogador: corpo pronto do mesmo tipo (com o uniforme
/// padrão) e, por cima, cada peça escolhida — **synchron** (`bForceSync = true`), damit sich
/// `LoadFullBodyPreset` und die einzelnen `LoadPreset`-Aufrufe nicht asynchron gegenseitig
/// abbrechen oder mit dem Standard-Gesicht überschreiben.
fn dress_look_now(
    engine: &Engine,
    actor: ObjectPtr,
    component: ObjectPtr,
    spec: &LookSpec,
) -> Result<()> {
    use arcantia_sdk::customizablecharacter::customizable_character_component as ccc;
    use phoenix::avatar_presets_manager::{FULL_NAME, functions};

    if is_fast_traveling_now(engine) {
        bail!("FastTravel aktiv — synchrones Remote-Aussehen verschoben");
    }

    if let Ok(mut async_cfg) = engine.frame(&ccc::functions::SET_ASYNC_LOAD)
        && async_cfg.set_bool("bInAsyncLoad", false).is_ok()
    {
        // SAFETY: game thread; component vivo.
        unsafe { engine.invoke(component, &mut async_cfg) };
    }

    let body = default_body(Some(spec.gender));
    let body_ok = load_body_now(engine, component, body, true, true)?;
    let manager = cdo(engine, FULL_NAME)?;

    let mut ordered: Vec<&AvatarPreset> = spec.look.presets.iter().collect();
    ordered.sort_by_key(|p| crate::game::preset_apply_order(p.slot));

    let mut applied = 0usize;
    let mut failed: Vec<&str> = Vec::new();
    for preset in &ordered {
        // SAFETY: game thread (contrato do módulo).
        let name = unsafe { engine.make_name(&preset.name) }?;
        let mut load = engine.frame(&functions::LOAD_PRESET)?;
        load.set("CCC", component)?;
        load.set::<u8>("PresetType", preset.slot.game_index())?;
        load.set("PresetName", name)?;
        load.set_raw("OnCharacterLoadComplete", &[0u8; DELEGATE_SIZE])?;
        load.set_bool("bForceSync", true)?;
        // SAFETY: game thread; função estática chamada no CDO.
        unsafe { engine.invoke(manager, &mut load) };
        if load.get_bool("ReturnValue").unwrap_or(false) {
            applied += 1;
        } else {
            failed.push(preset.name.as_str());
        }
    }
    info!(
        gender = spec.gender,
        body,
        body_ok,
        applied,
        total = ordered.len(),
        ?failed,
        presets = ?ordered.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
        "Remote-Charakter-Aussehen angewendet"
    );
    if let Some(ref outfit) = spec.outfit {
        apply_outfit_on_actor_now(engine, actor, component, outfit, true)?;
    }
    Ok(())
}

/// Präfix für farb- und transmog-treue `UGearManager`-Outfit-Slots innerhalb von `CharacterOutfit`.
pub(super) const GEAR_SLOT_PREFIX: &str = "Arc_Gear_";
pub(super) const HOUSE_SLOT_NAME: &str = "Arc_House";
pub(super) const HOOD_SLOT_NAME: &str = "Arc_Hood";
pub(super) const WAND_SLOT_NAME: &str = "Arc_Wand";

const GEAR_MANAGER_CLASS: &str = "Phoenix.GearManager";
const PHOENIX_BP_LIBRARY_CLASS: &str = "Phoenix.PhoenixBPLibrary";

const GEAR_GET_ACTOR_EQUIPPED: arcantia_sdk::FunctionRef = arcantia_sdk::FunctionRef {
    full_name: "Function Phoenix.GearManager.GetActorEquippedGearItemID",
    owner: GEAR_MANAGER_CLASS,
    name: "GetActorEquippedGearItemID",
    signature: "struct FGearItemID GetActorEquippedGearItemID(struct AActor* Actor, enum class EGearSlotIDEnum SlotID)",
    flags: "Final|Native|Static|Public|BlueprintCallable|BlueprintPure",
};

const GEAR_GET_APPEARANCE_OVERRIDE: arcantia_sdk::FunctionRef = arcantia_sdk::FunctionRef {
    full_name: "Function Phoenix.GearManager.GetEquippedGearAppearanceOverrideID",
    owner: GEAR_MANAGER_CLASS,
    name: "GetEquippedGearAppearanceOverrideID",
    signature: "struct FString GetEquippedGearAppearanceOverrideID(struct FString ActorId, enum class EGearSlotIDEnum SlotID)",
    flags: "Final|Native|Static|Public|BlueprintCallable|BlueprintPure",
};

const GEAR_GET_APPEARANCE_FROM_IDS: arcantia_sdk::FunctionRef = arcantia_sdk::FunctionRef {
    full_name: "Function Phoenix.GearManager.GetGearAppearanceFromGearIDs",
    owner: GEAR_MANAGER_CLASS,
    name: "GetGearAppearanceFromGearIDs",
    signature: "struct TMap<struct FName, struct FName> GetGearAppearanceFromGearIDs(struct TArray<struct FName>& GearIDs)",
    flags: "Final|Native|Static|Private|HasOutParms|BlueprintCallable",
};

const GEAR_EDITOR_LOAD_APPEARANCE: arcantia_sdk::FunctionRef = arcantia_sdk::FunctionRef {
    full_name: "Function Phoenix.GearManager.EditorLoadGearAppearance",
    owner: GEAR_MANAGER_CLASS,
    name: "EditorLoadGearAppearance",
    signature: "bool EditorLoadGearAppearance(struct AActor* Actor, struct FString GearAppearanceID, struct FString HouseIDOverride)",
    flags: "Final|Native|Static|Public|BlueprintCallable",
};

const GEAR_EDITOR_LOAD_GEAR: arcantia_sdk::FunctionRef = arcantia_sdk::FunctionRef {
    full_name: "Function Phoenix.GearManager.EditorLoadGear",
    owner: GEAR_MANAGER_CLASS,
    name: "EditorLoadGear",
    signature: "bool EditorLoadGear(struct AActor* Actor, struct FString GearID, bool bResetToEquipped)",
    flags: "Final|Native|Static|Public|BlueprintCallable",
};

const GEAR_EDITOR_CLEAR_SLOT: arcantia_sdk::FunctionRef = arcantia_sdk::FunctionRef {
    full_name: "Function Phoenix.GearManager.EditorClearSlot",
    owner: GEAR_MANAGER_CLASS,
    name: "EditorClearSlot",
    signature: "bool EditorClearSlot(struct AActor* Actor, enum class EGearSlotIDEnum SlotID)",
    flags: "Final|Native|Static|Public|BlueprintCallable",
};

const GEAR_IS_HOOD_UP: arcantia_sdk::FunctionRef = arcantia_sdk::FunctionRef {
    full_name: "Function Phoenix.GearManager.IsHoodUp",
    owner: GEAR_MANAGER_CLASS,
    name: "IsHoodUp",
    signature: "bool IsHoodUp(struct AActor* Actor)",
    flags: "Final|Native|Static|Public|BlueprintCallable",
};

const GEAR_SET_HOOD_POSITION: arcantia_sdk::FunctionRef = arcantia_sdk::FunctionRef {
    full_name: "Function Phoenix.GearManager.SetHoodPosition",
    owner: GEAR_MANAGER_CLASS,
    name: "SetHoodPosition",
    signature: "void SetHoodPosition(struct AActor* Actor, struct FGearItemID& GearItemID, bool bHoodUp, bool bRebuildCharacter)",
    flags: "Final|Native|Static|Public|HasOutParms|BlueprintCallable",
};

const BP_GET_OBJECT_HOUSE_ID: arcantia_sdk::FunctionRef = arcantia_sdk::FunctionRef {
    full_name: "Function Phoenix.PhoenixBPLibrary.GetObjectHouseID",
    owner: PHOENIX_BP_LIBRARY_CLASS,
    name: "GetObjectHouseID",
    signature: "enum class HouseIds GetObjectHouseID(struct AActor* Actor)",
    flags: "Final|Native|Static|Public|BlueprintCallable|BlueprintPure",
};

const SCENE_DOES_SOCKET_EXIST: arcantia_sdk::FunctionRef = arcantia_sdk::FunctionRef {
    full_name: "Function Engine.SceneComponent.DoesSocketExist",
    owner: "Engine.SceneComponent",
    name: "DoesSocketExist",
    signature: "bool DoesSocketExist(struct FName InSocketName)",
    flags: "Native|Public|BlueprintCallable|BlueprintPure|Const",
};

const CUSTOM_WAND_SET_STYLE: arcantia_sdk::FunctionRef = arcantia_sdk::FunctionRef {
    full_name: "Function BP_CustomizableWand.BP_CustomizableWand_C.SetWandStyle",
    owner: "BP_CustomizableWand.BP_CustomizableWand_C",
    name: "SetWandStyle",
    signature: "void SetWandStyle(struct FName NewWandName)",
    flags: "Public|HasDefaults|BlueprintCallable|BlueprintEvent",
};

/// Exaktes Speicherlayout von `Phoenix.FGearItemID` (`0x14` = 20 Bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
struct GearItemIdRaw {
    gear_id: FName,
    gear_variation: FName,
    is_equipped: u8,
    gear_item_slot: u8,
    pad: [u8; 2],
}

/// Prozessweiter Cache für den echten Zauberstab-Socket und Default-Stil des lokalen Spielers.
static LOCAL_WAND_SOCKET: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
static LOCAL_WAND_STYLE: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

fn house_name_from_enum(id: u8) -> &'static str {
    match id {
        0 => "Gryffindor",
        1 => "Hufflepuff",
        2 => "Ravenclaw",
        3 => "Slytherin",
        _ => "Gryffindor",
    }
}

fn is_empty_appearance(name: &str) -> bool {
    let trimmed = name.trim();
    trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("None")
        || trimmed.eq_ignore_ascii_case("Empty")
        || trimmed.eq_ignore_ascii_case("NoGear")
        || trimmed.to_ascii_lowercase().ends_with("_empty")
}

fn read_player_house_name_now(engine: &Engine, actor: ObjectPtr) -> String {
    if let Ok(bp_cdo) = cdo(engine, PHOENIX_BP_LIBRARY_CLASS)
        && let Ok(mut f) = engine.frame(&BP_GET_OBJECT_HOUSE_ID)
        && f.set("Actor", actor).is_ok()
    {
        // SAFETY: game thread; statische Methode auf CDO, actor lebt.
        unsafe { engine.invoke(bp_cdo, &mut f) };
        if let Ok(id) = f.get::<u8>("ReturnValue") {
            return house_name_from_enum(id).to_owned();
        }
    }
    "Gryffindor".to_owned()
}

fn read_local_wand_info_now(engine: &Engine, actor: ObjectPtr) -> Option<String> {
    // 1. Stil lesen (`Biped_Player.GetWandStyle`, Fallback `GetWandBaseStyle`).
    let mut style = String::new();
    for func in [
        &phoenix::biped_player::functions::GET_WAND_STYLE,
        &phoenix::biped_player::functions::GET_WAND_BASE_STYLE,
    ] {
        if let Ok(mut f) = engine.frame(func) {
            // SAFETY: game thread; actor ist der lebende lokale ABiped_Player.
            unsafe { engine.invoke(actor, &mut f) };
            if let Ok(fname) = f.get::<FName>("ReturnValue")
                && fname.comparison_index != 0
                // SAFETY: FName direkt vom Spiel geliefert.
                && let Some(text) = unsafe { engine.names.resolve(fname) }
                && !is_empty_appearance(&text)
            {
                style = text;
                break;
            }
        }
    }
    if !style.is_empty()
        && let Ok(mut g) = LOCAL_WAND_STYLE.lock()
        && g.as_deref() != Some(style.as_str())
    {
        info!(style = %style, "lokaler Zauberstab-Stil ermittelt");
        *g = Some(style.clone());
    }

    // 2. Einmalig den echten Hand-Socket vom aktiven lokalen `AWandTool` ermitteln.
    let need_socket = LOCAL_WAND_SOCKET.lock().is_ok_and(|g| g.is_none());
    if need_socket
        && let Ok(mut f) = engine.frame(&phoenix::biped_character::functions::GET_WAND)
    {
        // SAFETY: game thread; actor lebt.
        unsafe { engine.invoke(actor, &mut f) };
        if let Ok(wand) = f.get::<ObjectPtr>("ReturnValue")
            && wand != 0
            && engine.is_live(wand)
        {
            // `ATool::AttachSocket` liegt laut Toolset_classes.h bei Offset +0x278.
            let mut found_socket = None;
            if let Some(fname) = read_checked::<FName>(wand + 0x278)
                && fname.comparison_index != 0
                // SAFETY: FName aus lebendem ATool.
                && let Some(s) = unsafe { engine.names.resolve(fname) }
                && !s.is_empty()
                && !s.eq_ignore_ascii_case("None")
            {
                found_socket = Some(s);
            }
            if found_socket.is_none()
                && let Some(root) = pointer(wand, engine::actor::offsets::ROOT_COMPONENT)
                    .filter(|p| engine.is_live(*p))
                && let Ok(mut gf) = engine.frame(&engine::scene_component::functions::GET_ATTACH_SOCKET_NAME)
            {
                // SAFETY: game thread; root ist lebendes USceneComponent.
                unsafe { engine.invoke(root, &mut gf) };
                if let Ok(fname) = gf.get::<FName>("ReturnValue")
                    && fname.comparison_index != 0
                    // SAFETY: FName direkt vom Spiel geliefert.
                    && let Some(s) = unsafe { engine.names.resolve(fname) }
                    && !s.is_empty()
                    && !s.eq_ignore_ascii_case("None")
                {
                    found_socket = Some(s);
                }
            }
            if let Some(sock) = found_socket
                && let Ok(mut g) = LOCAL_WAND_SOCKET.lock()
            {
                info!(socket = %sock, "echter Zauberstab-Socket vom lokalen Spieler ermittelt");
                *g = Some(sock);
            }
        }
    }

    (!style.is_empty()).then_some(style)
}

fn resolve_gear_appearances_now(
    engine: &Engine,
    gear_cdo: ObjectPtr,
    gear_ids: &[FName],
) -> HashMap<(u32, u32), String> {
    let mut out = HashMap::new();
    if gear_ids.is_empty() {
        return out;
    }
    let arr = RawArray {
        data: gear_ids.as_ptr() as usize,
        num: i32::try_from(gear_ids.len()).unwrap_or(0),
        max: i32::try_from(gear_ids.len()).unwrap_or(0),
    };
    let pairs_opt = TL_GEAR_APPEARANCE_FROM_IDS_FRAME.with(|slot| -> Option<Vec<(FName, FName)>> {
        let mut guard = slot.borrow_mut();
        if guard.as_ref().is_none_or(|f| !f.is_function_valid(engine)) {
            *guard = engine.frame(&GEAR_GET_APPEARANCE_FROM_IDS).ok();
        }
        let f = guard.as_mut()?;
        // KEIN `f.reset()`: `ReturnValue` (`TMap<FName, FName>`) bleibt erhalten, damit UE4 den
        // vorherigen Puffer bei der Zuweisung freigibt.
        f.set("GearIDs", arr).ok()?;
        // SAFETY: game thread; statische Methode auf CDO; `gear_ids` lebt bis nach invoke.
        unsafe { engine.invoke(gear_cdo, f) };
        let raw_map = f.raw("ReturnValue").ok()?;
        read_name_name_map(raw_map).ok()
    });
    let Some(pairs) = pairs_opt else {
        return out;
    };
    for (k, v) in pairs {
        if v.comparison_index == 0 {
            continue;
        }
        // SAFETY: FName aus frisch vom Spiel zurückgegebener TMap.
        if let Some(text) = unsafe { engine.names.resolve(v) }
            && !is_empty_appearance(&text)
        {
            out.insert((k.comparison_index, k.number), text);
        }
    }
    out
}

/// Liest die aktuell sichtbare Kleidung inkl. **Farben, Material-Overrides, Transmog, Hausfarbe,
/// Kapuze und Zauberstab-Stil** über `Phoenix.GearManager` + `Phoenix.Biped_Player`.
///
/// Überträgt die 6 `EGearSlotIDEnum`-Slots (`Arc_Gear_0..5`), `Arc_House`, `Arc_Hood` und
/// `Arc_Wand` im v9-kompatiblen `CharacterOutfit`. So bleiben auf Remote-Puppets alle echten
/// Farben, Texturen und Haus-Wappen erhalten (statt weißer ungefärbter Basis-Meshes).
pub(super) fn read_outfit_now(
    engine: &Engine,
    actor: ObjectPtr,
) -> Result<Option<CharacterOutfit>> {
    use arcantia_sdk::customizablecharacter::customizable_character_component as ccc;

    if is_fast_traveling_now(engine) || is_character_loading_now(engine, actor) {
        return Ok(None);
    }
    let component = component_now(engine, actor, ccc::FULL_NAME)?;
    if component == 0 || !engine.is_live(component) {
        return Ok(None);
    }

    // Charakter-ID (`"Player0"`) für Transmog-Abfrage holen.
    let mut actor_id_str = "Player0".to_owned();
    if let Ok(mut id_f) = engine.frame(&ccc::functions::GET_CHARACTER_ID) {
        // SAFETY: game thread; component lebt.
        unsafe { engine.invoke(component, &mut id_f) };
        if let Ok(fname) = id_f.get::<FName>("OutCharacterID")
            && fname.comparison_index != 0
            // SAFETY: FName vom Spiel zurückgegeben.
            && let Some(resolved) = unsafe { engine.names.resolve(fname) }
            && !resolved.is_empty()
            && !resolved.eq_ignore_ascii_case("None")
        {
            actor_id_str = resolved;
        }
    }

    let wand_style = read_local_wand_info_now(engine, actor);

    if let Ok(gear_cdo) = cdo(engine, GEAR_MANAGER_CLASS)
        && let Ok(mut eq_f) = engine.frame(&GEAR_GET_ACTOR_EQUIPPED)
        && engine.frame(&GEAR_GET_APPEARANCE_OVERRIDE).is_ok()
    {
        let mut raw_slots: [Option<(FName, String, Option<String>)>; 6] = Default::default();
        let mut lookup_ids: Vec<FName> = Vec::new();
        let actor_id_ue = UeString::new(&actor_id_str);

        for slot in 0u8..6u8 {
            // 1. Transmog-Override prüfen (`GetEquippedGearAppearanceOverrideID`).
            // WICHTIG: Persistenter `thread_local!`-CallFrame OHNE `.reset()` auf dem
            // `ReturnValue`-`FString`, damit UE4s `FString::operator=` den vorigen Heap-Puffer freigibt!
            let override_str = TL_GEAR_APPEARANCE_OVERRIDE_FRAME.with(|tl| -> String {
                let mut guard = tl.borrow_mut();
                if guard.as_ref().is_none_or(|f| !f.is_function_valid(engine)) {
                    *guard = engine.frame(&GEAR_GET_APPEARANCE_OVERRIDE).ok();
                }
                let Some(ov_f) = guard.as_mut() else {
                    return String::new();
                };
                if ov_f.set("ActorId", actor_id_ue.as_fstring()).is_ok()
                    && ov_f.set::<u8>("SlotID", slot).is_ok()
                {
                    // SAFETY: game thread; statische Methode auf CDO; `actor_id_ue` lebt.
                    unsafe { engine.invoke(gear_cdo, ov_f) };
                    if let Ok(ret) = ov_f.get::<RawArray>("ReturnValue") {
                        return read_fstring(ret);
                    }
                }
                String::new()
            });

            // 2. Ausgerüstetes Item lesen (`GetActorEquippedGearItemID`).
            eq_f.reset();
            let mut gear_fname = FName {
                comparison_index: 0,
                number: 0,
            };
            let mut gear_name = String::new();
            if eq_f.set("Actor", actor).is_ok() && eq_f.set::<u8>("SlotID", slot).is_ok() {
                // SAFETY: game thread; statische Methode auf CDO; actor lebt.
                unsafe { engine.invoke(gear_cdo, &mut eq_f) };
                if let Ok(item) = eq_f.get::<GearItemIdRaw>("ReturnValue")
                    && item.gear_id.comparison_index != 0
                    // SAFETY: FName direkt vom Spiel geliefert.
                    && let Some(text) = unsafe { engine.names.resolve(item.gear_id) }
                    && !is_empty_appearance(&text)
                {
                    gear_fname = item.gear_id;
                    gear_name = text;
                }
            }

            let trimmed_ov = override_str.trim();
            if !trimmed_ov.is_empty() {
                // Transmog gesetzt (kann auch `"Empty"` / `*_Empty` für unsichtbar sein).
                let resolved_ov = if is_empty_appearance(trimmed_ov) {
                    String::new()
                } else {
                    trimmed_ov.to_owned()
                };
                raw_slots[slot as usize] = Some((gear_fname, gear_name, Some(resolved_ov)));
            } else if !gear_name.is_empty() {
                lookup_ids.push(gear_fname);
                raw_slots[slot as usize] = Some((gear_fname, gear_name, None));
            }
        }

        let mapped = resolve_gear_appearances_now(engine, gear_cdo, &lookup_ids);
        let mut pieces = Vec::with_capacity(9);
        let mut active_gear = 0usize;

        for (slot, entry) in raw_slots.iter().enumerate() {
            let appearance = match entry {
                Some((_, _, Some(ov))) => ov.clone(),
                Some((fname, gear_name, None)) => mapped
                    .get(&(fname.comparison_index, fname.number))
                    .cloned()
                    .unwrap_or_else(|| gear_name.clone()),
                None => String::new(),
            };
            if !appearance.is_empty() {
                active_gear += 1;
            }
            pieces.push(OutfitPiece {
                slot: format!("{GEAR_SLOT_PREFIX}{slot}"),
                piece: appearance,
            });
        }

        if active_gear > 0 {
            let house = read_player_house_name_now(engine, actor);
            pieces.push(OutfitPiece {
                slot: HOUSE_SLOT_NAME.to_owned(),
                piece: house,
            });

            let mut hood_up = false;
            if let Ok(mut hf) = engine.frame(&GEAR_IS_HOOD_UP)
                && hf.set("Actor", actor).is_ok()
            {
                // SAFETY: game thread; statische Methode auf CDO; actor lebt.
                unsafe { engine.invoke(gear_cdo, &mut hf) };
                hood_up = hf.get_bool("ReturnValue").unwrap_or(false);
            }
            pieces.push(OutfitPiece {
                slot: HOOD_SLOT_NAME.to_owned(),
                piece: if hood_up { "1" } else { "0" }.to_owned(),
            });

            if let Some(style) = wand_style {
                pieces.push(OutfitPiece {
                    slot: WAND_SLOT_NAME.to_owned(),
                    piece: style,
                });
            }

            pieces.sort_by(|a, b| a.slot.cmp(&b.slot));
            let outfit = CharacterOutfit { pieces };
            if arcantia_protocol::validate::character_outfit(&outfit).is_ok() {
                return Ok(Some(outfit));
            }
        }
    }

    // Fallback (z. B. ganz frühe Intro-Phase ohne GearManager-Einträge).
    read_legacy_addon_outfit_now(engine, component)
}

fn read_legacy_addon_outfit_now(
    engine: &Engine,
    component: ObjectPtr,
) -> Result<Option<CharacterOutfit>> {
    use arcantia_sdk::customizablecharacter::customizable_character_component as ccc;

    static OUTFIT_SLOTS: std::sync::Mutex<Option<Vec<(FName, String)>>> =
        std::sync::Mutex::new(None);
    let slots = {
        let mut guard = OUTFIT_SLOTS
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(ref cached) = *guard {
            cached.clone()
        } else {
            let ccc_cdo = cdo(engine, ccc::FULL_NAME)?;
            let mut frame = engine.frame(&ccc::functions::GET_ALL_OUTFIT_ITEM_TYPES)?;
            // SAFETY: game thread; statische Methode auf CDO.
            unsafe { engine.invoke(ccc_cdo, &mut frame) };
            let array: RawArray = frame.get("ReturnValue")?;
            let mut resolved = Vec::new();
            if array.data != 0 && array.num > 0 {
                let count = (array.num as usize).min(MAX_OUTFIT_SLOTS * 2);
                for i in 0..count {
                    let Some(fname) =
                        read_checked::<FName>(array.data + i * core::mem::size_of::<FName>())
                    else {
                        break;
                    };
                    if fname.comparison_index == 0 {
                        continue;
                    }
                    // SAFETY: FName aus frisch vom Spiel gefülltem TArray.
                    if let Some(text) = unsafe { engine.names.resolve(fname) }
                        && !text.is_empty()
                        && !text.eq_ignore_ascii_case("None")
                        && !resolved.iter().any(|(_, s): &(FName, String)| s == &text)
                    {
                        resolved.push((fname, text));
                        if resolved.len() >= MAX_OUTFIT_SLOTS {
                            break;
                        }
                    }
                }
            }
            if !resolved.is_empty() {
                *guard = Some(resolved.clone());
            }
            resolved
        }
    };
    if slots.is_empty() {
        return Ok(None);
    }

    let mut f = engine.frame(&ccc::functions::GET_ADD_ON_MESH_PIECE_NAME)?;
    let mut pieces = Vec::with_capacity(slots.len());
    let mut non_empty = 0usize;
    for (slot_fname, slot_name) in &slots {
        f.reset();
        f.set("Name", *slot_fname)?;
        // SAFETY: game thread; component lebt.
        unsafe { engine.invoke(component, &mut f) };
        let piece_fname: FName = f.get("ReturnValue").unwrap_or(FName {
            comparison_index: 0,
            number: 0,
        });
        let piece_name = if piece_fname.comparison_index == 0 {
            String::new()
        } else {
            // SAFETY: FName direkt von GetAddOnMeshPieceName zurückgegeben.
            let raw = unsafe { engine.names.resolve(piece_fname) }.unwrap_or_default();
            if raw.eq_ignore_ascii_case("None") {
                String::new()
            } else {
                raw
            }
        };
        if !piece_name.is_empty() {
            non_empty += 1;
        }
        pieces.push(OutfitPiece {
            slot: slot_name.clone(),
            piece: piece_name,
        });
    }
    if non_empty == 0 {
        return Ok(None);
    }
    pieces.sort_by(|a, b| a.slot.cmp(&b.slot));
    let outfit = CharacterOutfit { pieces };
    if arcantia_protocol::validate::character_outfit(&outfit).is_err() {
        return Ok(None);
    }
    Ok(Some(outfit))
}

/// Extrahiert den synchronisierten Zauberstab-Stil (`Arc_Wand`) aus einem `CharacterOutfit`.
pub(super) fn extract_wand_style(outfit: &CharacterOutfit) -> Option<String> {
    outfit
        .pieces
        .iter()
        .find(|p| p.slot == WAND_SLOT_NAME && !is_empty_appearance(&p.piece))
        .map(|p| p.piece.clone())
}

/// Prüft, ob ein `CharacterOutfit` bereits im neuen farb-/transmog-treuen `Arc_Gear_*`-Format vorliegt.
pub(super) fn has_gear_appearance_slots(outfit: &CharacterOutfit) -> bool {
    outfit
        .pieces
        .iter()
        .any(|p| p.slot.starts_with(GEAR_SLOT_PREFIX))
}

/// Wendet Kleidung / Outfits / Transmog auf einem Remote-Puppet an (mit echten Farben &
/// Haus-Material-Overrides über `UGearManager::EditorLoadGearAppearance` + `EditorClearSlot`).
/// Verändert ausschließlich das Remote-Puppet — das lokale Inventar bleibt völlig unberührt.
pub(super) fn apply_outfit_now(
    engine: &Engine,
    actor: ObjectPtr,
    outfit: &CharacterOutfit,
) -> Result<()> {
    use arcantia_sdk::customizablecharacter::customizable_character_component as ccc;

    if is_fast_traveling_now(engine) || in_fast_travel_window() {
        bail!("FastTravel aktiv — Remote-Outfit verschoben");
    }
    let component = component_now(engine, actor, ccc::FULL_NAME)?;
    if component == 0 || !engine.is_live(component) {
        bail!("Puppet ohne CustomizableCharacterComponent");
    }
    apply_outfit_on_actor_now(engine, actor, component, outfit, true)
}

/// Wendet die vom Server gespeicherte Kleidung / Transmog auf den **lokalen Spieler** an.
///
/// Verwirft alte Legacy-`SetAddOnMesh`-Einträge (ohne `Arc_Gear_*`), damit niemals wieder
/// Material-Farbparameter auf Weiß zurückgesetzt werden. Bei `Arc_Gear_*`-Einträgen wird
/// nur eingegriffen, falls der lokale Spieler (z. B. ohne geladenen Vollspielstand) noch
/// abweichende Kleidung trägt.
pub(super) fn apply_local_outfit_now(
    engine: &Engine,
    actor: ObjectPtr,
    outfit: &CharacterOutfit,
) -> Result<bool> {
    use arcantia_sdk::customizablecharacter::customizable_character_component as ccc;

    if outfit.pieces.is_empty() || !has_gear_appearance_slots(outfit) {
        return Ok(true);
    }
    if is_fast_traveling_now(engine)
        || in_fast_travel_window()
        || is_character_loading_now(engine, actor)
    {
        return Ok(false);
    }
    let component = component_now(engine, actor, ccc::FULL_NAME)?;
    if component == 0 || !engine.is_live(component) {
        return Ok(false);
    }
    // Wenn der lokale Vollspielstand bereits dasselbe Outfit geladen hat, keinen unnötigen Reload auslösen.
    if let Ok(Some(current)) = read_outfit_now(engine, actor)
        && current == *outfit
    {
        return Ok(true);
    }
    apply_outfit_on_actor_now(engine, actor, component, outfit, false)?;
    Ok(true)
}

fn apply_outfit_on_actor_now(
    engine: &Engine,
    actor: ObjectPtr,
    component: ObjectPtr,
    outfit: &CharacterOutfit,
    is_remote: bool,
) -> Result<()> {
    use arcantia_sdk::customizablecharacter::customizable_character_component as ccc;

    if outfit.pieces.is_empty() {
        return Ok(());
    }
    if is_fast_traveling_now(engine) || in_fast_travel_window() {
        bail!("FastTravel aktiv — Outfit verschoben");
    }

    if has_gear_appearance_slots(outfit) {
        let gear_cdo = cdo(engine, GEAR_MANAGER_CLASS)?;
        let house = outfit
            .pieces
            .iter()
            .find(|p| p.slot == HOUSE_SLOT_NAME && !p.piece.is_empty())
            .map(|p| p.piece.as_str())
            .unwrap_or("Gryffindor");
        let house_ue = UeString::new(house);

        let mut loaded = 0usize;
        let mut cleared = 0usize;
        let mut failed: Vec<String> = Vec::new();
        let mut back_gear_id: Option<String> = None;

        for slot in 0u8..6u8 {
            let key = format!("{GEAR_SLOT_PREFIX}{slot}");
            let Some(item) = outfit.pieces.iter().find(|p| p.slot == key) else {
                continue;
            };
            if is_empty_appearance(&item.piece) {
                if let Ok(mut cf) = engine.frame(&GEAR_EDITOR_CLEAR_SLOT)
                    && cf.set("Actor", actor).is_ok()
                    && cf.set::<u8>("SlotID", slot).is_ok()
                {
                    // SAFETY: game thread; statische Methode auf CDO; actor lebt.
                    unsafe { engine.invoke(gear_cdo, &mut cf) };
                    cleared += 1;
                }
                continue;
            }
            if slot == 2 {
                back_gear_id = Some(item.piece.clone());
            }
            let app_ue = UeString::new(&item.piece);
            let mut ok = false;
            if let Ok(mut lf) = engine.frame(&GEAR_EDITOR_LOAD_APPEARANCE)
                && lf.set("Actor", actor).is_ok()
                && lf.set("GearAppearanceID", app_ue.as_fstring()).is_ok()
                && lf.set("HouseIDOverride", house_ue.as_fstring()).is_ok()
            {
                // SAFETY: game thread; statische Methode auf CDO; FStrings leben bis nach invoke.
                unsafe { engine.invoke(gear_cdo, &mut lf) };
                ok = lf.get_bool("ReturnValue").unwrap_or(false);
            }
            if !ok
                && let Ok(mut gf) = engine.frame(&GEAR_EDITOR_LOAD_GEAR)
                && gf.set("Actor", actor).is_ok()
                && gf.set("GearID", app_ue.as_fstring()).is_ok()
                && gf.set_bool("bResetToEquipped", false).is_ok()
            {
                // SAFETY: game thread; Fallback für rohe GearID.
                unsafe { engine.invoke(gear_cdo, &mut gf) };
                ok = gf.get_bool("ReturnValue").unwrap_or(false);
            }
            if ok {
                loaded += 1;
            } else {
                failed.push(format!("{slot}={}", item.piece));
            }
        }

        // Kapuzen-Zustand übernehmen (nur wenn ein Umhang/Back-Slot gesetzt ist).
        if let Some(back_id) = back_gear_id
            && let Some(hood_piece) = outfit.pieces.iter().find(|p| p.slot == HOOD_SLOT_NAME)
        {
            let hood_up = hood_piece.piece == "1";
            // SAFETY: game thread (contrato do módulo).
            if let Ok(back_fname) = unsafe { engine.make_name(&back_id) }
                && let Ok(mut hf) = engine.frame(&GEAR_SET_HOOD_POSITION)
            {
                let item_id = GearItemIdRaw {
                    gear_id: back_fname,
                    gear_variation: FName {
                        comparison_index: 0,
                        number: 0,
                    },
                    is_equipped: 1,
                    gear_item_slot: 2,
                    pad: [0; 2],
                };
                if hf.set("Actor", actor).is_ok()
                    && hf.set("GearItemID", item_id).is_ok()
                    && hf.set_bool("bHoodUp", hood_up).is_ok()
                    && hf.set_bool("bRebuildCharacter", true).is_ok()
                {
                    // SAFETY: game thread; statische Methode auf CDO.
                    unsafe { engine.invoke(gear_cdo, &mut hf) };
                }
            }
        }

        info!(
            remote = is_remote,
            house,
            loaded,
            cleared,
            ?failed,
            "farbtreue GearManager-Kleidung/Transmog angewendet"
        );
        return Ok(());
    }

    // Legacy-Fallback (nur für Remote-Puppets von älteren Clients — niemals bResetMaterialParams=true!).
    if !is_remote {
        return Ok(());
    }
    if let Ok(mut async_cfg) = engine.frame(&ccc::functions::SET_ASYNC_LOAD)
        && async_cfg.set_bool("bInAsyncLoad", false).is_ok()
    {
        // SAFETY: game thread; component lebt.
        unsafe { engine.invoke(component, &mut async_cfg) };
    }
    let mut set_count = 0usize;
    let mut cleared_count = 0usize;
    for item in &outfit.pieces {
        if item.slot.starts_with("Arc_") {
            continue;
        }
        // SAFETY: game thread (contrato do módulo).
        let slot_fname = unsafe { engine.make_name(&item.slot) }?;
        let piece_fname = if item.piece.is_empty() {
            cleared_count += 1;
            FName {
                comparison_index: 0,
                number: 0,
            }
        } else {
            set_count += 1;
            // SAFETY: game thread (contrato do módulo).
            unsafe { engine.make_name(&item.piece) }?
        };
        let mut set = engine.frame(&ccc::functions::SET_ADD_ON_MESH)?;
        set.set("CharacterPieceType", slot_fname)?;
        set.set("CharacterPieceName", piece_fname)?;
        set.set_bool("bResetMaterialParams", false)?;
        // SAFETY: game thread; component lebt.
        unsafe { engine.invoke(component, &mut set) };
    }
    let mut rebuild = engine.frame(&ccc::functions::REBUILD_ADD_ON_MESHES)?;
    // SAFETY: game thread; baut AddOn-Meshes für das Legacy-Outfit neu.
    unsafe { engine.invoke(component, &mut rebuild) };
    info!(
        set_count,
        cleared_count,
        "Legacy-Remote-Kleidung angewendet (ohne Material-Reset)"
    );
    Ok(())
}

fn load_body_now(
    engine: &Engine,
    component: ObjectPtr,
    body: &str,
    force_sync: bool,
    show_default_gear: bool,
) -> Result<bool> {
    use phoenix::avatar_presets_manager::{FULL_NAME, functions};

    let manager = cdo(engine, FULL_NAME)?;
    // SAFETY: game thread (contrato do módulo).
    let name = unsafe { engine.make_name(body) }?;
    let mut frame = engine.frame(&functions::LOAD_FULL_BODY_PRESET)?;
    frame.set("CCC", component)?;
    frame.set("PresetName", name)?;
    frame.set_raw("OnCharacterLoadComplete", &[0u8; DELEGATE_SIZE])?;
    frame.set_bool("bForceSync", force_sync)?;
    frame.set_bool("bShowDefaultAvatarGear", show_default_gear)?;
    // SAFETY: game thread; função estática chamada no CDO.
    unsafe { engine.invoke(manager, &mut frame) };
    Ok(frame.get_bool("ReturnValue").unwrap_or(false))
}

/// 3D-Zielstrahl (`LineTraceSingle`) in echter Blickrichtung (`pitch`, `yaw`), damit gezauberte
/// Boden-/Wand-Zielpunkte exakt dort einschlagen, wo der Spieler tatsächlich hinzielt.
pub(super) fn aim_hit_point_now(
    engine: &Engine,
    actor: ObjectPtr,
    start: Vec3,
    pitch_deg: f32,
    yaw_deg: f32,
    max_dist: f32,
) -> Option<Vec3> {
    use engine::kismet_system_library::{FULL_NAME, functions};
    /// `FHitResult.ImpactPoint` (`0x18`, 3× `f32`).
    const IMPACT_OFFSET: usize = 0x18;
    const FLAGS_OFFSET: usize = 0x5d;

    let library = cdo(engine, FULL_NAME).ok()?;
    let (yaw, pitch) = (yaw_deg.to_radians(), pitch_deg.to_radians());
    let flat = max_dist * pitch.cos();
    let end = Vec3::new(
        start.x + yaw.cos() * flat,
        start.y + yaw.sin() * flat,
        start.z + max_dist * pitch.sin(),
    );
    let ignore = [actor];
    let mut trace = engine.frame(&functions::LINE_TRACE_SINGLE).ok()?;
    trace.set("WorldContextObject", actor).ok()?;
    trace.set("Start", fvector(start)).ok()?;
    trace.set("End", fvector(end)).ok()?;
    // `ETraceTypeQuery::TraceTypeQuery1` (Visibility) trifft Boden, Wände & Objekte.
    trace.set::<u8>("TraceChannel", 0).ok()?;
    trace.set_bool("bTraceComplex", false).ok()?;
    trace
        .set(
            "ActorsToIgnore",
            RawArray {
                data: ignore.as_ptr() as usize,
                num: 1,
                max: 1,
            },
        )
        .ok()?;
    trace.set_bool("bIgnoreSelf", true).ok()?;
    // SAFETY: game thread; statische Methode auf CDO; `ignore` lebt bis nach invoke.
    unsafe { engine.invoke(library, &mut trace) };
    if !trace.get_bool("ReturnValue").unwrap_or(false) {
        return None;
    }
    let hit = trace.raw("OutHit").ok()?;
    if hit.get(FLAGS_OFFSET).copied().unwrap_or(0) & 0x02 != 0 {
        return None;
    }
    let x = f32::from_le_bytes(hit.get(IMPACT_OFFSET..IMPACT_OFFSET + 4)?.try_into().ok()?);
    let y = f32::from_le_bytes(
        hit.get(IMPACT_OFFSET + 4..IMPACT_OFFSET + 8)?
            .try_into()
            .ok()?,
    );
    let z = f32::from_le_bytes(
        hit.get(IMPACT_OFFSET + 8..IMPACT_OFFSET + 12)?
            .try_into()
            .ok()?,
    );
    Some(Vec3::new(x, y, z))
}

/// Liefert die echte Boden-Oberfläche (`ImpactPoint.Z`) direkt bei `pos` (für Einschlag-VFX,
/// damit Boden-Explosionen niemals unter schrägem Gelände verschwinden).
pub(super) fn surface_z_now(engine: &Engine, world_ctx: ObjectPtr, pos: Vec3) -> Option<f32> {
    use engine::kismet_system_library::{FULL_NAME, functions};
    const IMPACT_Z: usize = 0x18 + 8;

    let library = cdo(engine, FULL_NAME).ok()?;
    let mut trace = engine.frame(&functions::LINE_TRACE_SINGLE).ok()?;
    trace.set("WorldContextObject", world_ctx).ok()?;
    trace
        .set("Start", fvector(Vec3::new(pos.x, pos.y, pos.z + 250.0)))
        .ok()?;
    trace
        .set("End", fvector(Vec3::new(pos.x, pos.y, pos.z - 400.0)))
        .ok()?;
    trace.set::<u8>("TraceChannel", 0).ok()?;
    trace.set_bool("bTraceComplex", false).ok()?;
    trace.set_bool("bIgnoreSelf", true).ok()?;
    // SAFETY: game thread; statische Methode auf CDO; world_ctx lebt.
    unsafe { engine.invoke(library, &mut trace) };
    if !trace.get_bool("ReturnValue").unwrap_or(false) {
        return None;
    }
    let hit = trace.raw("OutHit").ok()?;
    let bytes: [u8; 4] = hit.get(IMPACT_Z..IMPACT_Z + 4)?.try_into().ok()?;
    Some(f32::from_le_bytes(bytes))
}

/// `position` com a altura do chão logo abaixo (ou acima) dela. Sem chão carregado por perto,
/// devolve a própria `position`.
pub(super) fn on_ground_now(engine: &Engine, actor: ObjectPtr, position: Vec3) -> Vec3 {
    ground_height_now(engine, actor, position).map_or(position, |z| Vec3 { z, ..position })
}

/// Echte Ingame-Kollisionsabfrage (Kapsel-Sweep mit Profil `"Pawn"`, genau wie UE4s
/// `UCharacterMovementComponent::FindFloor`) — trifft ausschließlich begehbare Boden-Kollision
/// statt Deko/Laub im Visibility-Kanal. Fällt nur bei fehlendem Treffer auf `LineTraceSingle` zurück.
fn ground_height_now(engine: &Engine, actor: ObjectPtr, position: Vec3) -> Option<f32> {
    use engine::kismet_system_library::{FULL_NAME, functions};
    /// Suchbereich: 1,8 m über bis 30 m unter der Server-Position (vermeidet Torbögen/Dächer).
    const ABOVE: f32 = 180.0;
    const BELOW: f32 = 3_000.0;
    /// `FHitResult.Location.Z` (exakte Kapsel-Mitte beim Bodenkontakt).
    const LOC_Z: usize = 0x0c + 8;
    /// `FHitResult.ImpactPoint.Z` (exakte Boden-Oberfläche).
    const IMPACT_Z: usize = 0x18 + 8;
    /// `FHitResult.bStartPenetrating` (Bit 1 an Offset 0x5d).
    const FLAGS_OFFSET: usize = 0x5d;

    let library = cdo(engine, FULL_NAME).ok()?;
    let capsule_half = half_height(actor)?;
    let capsule_radius = capsule_radius(actor).unwrap_or(28.0).clamp(12.0, 32.0);
    let mesh_drop = mesh_foot_drop(actor);
    // Korrektur, falls Character.Mesh tiefer hängt als die Kapsel-Unterkante (z. B. BP_Student_C:
    // CapsuleHalfHeight = 88 cm, Mesh.RelativeLocation.Z = -90 cm -> +2 cm, damit die Sohle exakt
    // auf dem Boden liegt und weder einsinkt noch schwebt).
    let mesh_extra = mesh_drop
        .map(|m| (m - capsule_half).clamp(0.0, 20.0))
        .unwrap_or(0.0);
    let at = |z: f32| FVector {
        x: position.x,
        y: position.y,
        z,
    };

    // 1. Primär: echter UE4-Kapsel-Sweep mit Kollisionsprofil "Pawn" (wie der echte Spieler).
    let mut swept: Option<(f32, f32, &'static str)> = None;
    // SAFETY: game thread; FNamePool in Engine::init validiert.
    if let Ok(profile) = unsafe { engine.make_name("Pawn") }
        && let Ok(mut trace) = engine.frame(&functions::CAPSULE_TRACE_SINGLE_BY_PROFILE)
    {
        if trace.set("WorldContextObject", actor).is_ok()
            && trace.set("Start", at(position.z + ABOVE)).is_ok()
            && trace.set("End", at(position.z - BELOW)).is_ok()
            && trace.set::<f32>("Radius", capsule_radius).is_ok()
            && trace.set::<f32>("HalfHeight", capsule_half).is_ok()
            && trace.set("ProfileName", profile).is_ok()
            && trace.set_bool("bTraceComplex", false).is_ok()
            && trace.set_bool("bIgnoreSelf", true).is_ok()
        {
            // SAFETY: game thread; statische Funktion auf CDO; actor vivo.
            unsafe { engine.invoke(library, &mut trace) };
            if trace.get_bool("ReturnValue").unwrap_or(false)
                && let Ok(hit) = trace.raw("OutHit")
                && let Some(flags) = hit.get(FLAGS_OFFSET).copied()
                && (flags & 0x02) == 0
                && let (Some(loc_bytes), Some(imp_bytes)) = (
                    hit.get(LOC_Z..LOC_Z + 4),
                    hit.get(IMPACT_Z..IMPACT_Z + 4),
                )
            {
                let loc_z = f32::from_le_bytes(loc_bytes.try_into().ok()?);
                let imp_z = f32::from_le_bytes(imp_bytes.try_into().ok()?);
                if loc_z.is_finite() && imp_z.is_finite() {
                    swept = Some((loc_z + mesh_extra, imp_z, "CapsulePawn"));
                }
            }
        }
    }

    // 2. Fallback: klassischer LineTraceSingle, falls der Kapsel-Sweep im Start überlappte.
    let (height, ground, method) = match swept {
        Some(v) => v,
        None => {
            let mut trace = engine.frame(&functions::LINE_TRACE_SINGLE).ok()?;
            trace.set("WorldContextObject", actor).ok()?;
            trace.set("Start", at(position.z + ABOVE)).ok()?;
            trace.set("End", at(position.z - BELOW)).ok()?;
            trace.set_bool("bTraceComplex", false).ok()?;
            trace.set_bool("bIgnoreSelf", true).ok()?;
            // SAFETY: game thread; statische Funktion auf CDO; actor vivo.
            unsafe { engine.invoke(library, &mut trace) };
            if !trace.get_bool("ReturnValue").ok()? {
                return None;
            }
            let hit = trace.raw("OutHit").ok()?;
            let ground = f32::from_le_bytes(hit.get(IMPACT_Z..IMPACT_Z + 4)?.try_into().ok()?);
            (ground + capsule_half + mesh_extra, ground, "LineFallback")
        }
    };

    // Einmal pro Actor-Kapselgröße loggen, damit sowohl Menschen (88 cm) als auch Monster sichtbar sind.
    static LOGGED_HEIGHTS: std::sync::Mutex<Vec<i32>> = std::sync::Mutex::new(Vec::new());
    let bucket = capsule_half.round() as i32;
    let first = LOGGED_HEIGHTS
        .lock()
        .map(|mut v| {
            if v.contains(&bucket) {
                false
            } else {
                v.push(bucket);
                true
            }
        })
        .unwrap_or(false);
    if first {
        info!(
            method,
            capsule_half,
            capsule_radius,
            ?mesh_drop,
            mesh_extra,
            ground,
            final_z = height,
            "Boden-Kollision (Kapsel-Sweep) berechnet"
        );
    }

    height.is_finite().then_some(height)
}

/// Radius der Kollisionskapsel des Charakters, in cm. Só leitura.
fn capsule_radius(actor: ObjectPtr) -> Option<f32> {
    let capsule = read_checked::<usize>(actor + engine::character::offsets::CAPSULE_COMPONENT)
        .filter(|c| *c != 0)?;
    let radius: f32 =
        read_checked(capsule + engine::capsule_component::offsets::CAPSULE_RADIUS)?;
    let scale: FVector =
        read_checked(capsule + engine::scene_component::offsets::RELATIVE_SCALE3_D)?;
    let scaled = radius * scale.x.max(scale.y);
    (scaled.is_finite() && scaled > 0.0).then_some(scaled)
}

/// Abstand von der Actor-Mitte bis zum Ursprung (Füße) des `Character.Mesh`, in cm.
fn mesh_foot_drop(actor: ObjectPtr) -> Option<f32> {
    let mesh = read_checked::<usize>(actor + engine::character::offsets::MESH).filter(|m| *m != 0)?;
    let rel_loc: FVector = read_checked(mesh + engine::scene_component::offsets::RELATIVE_LOCATION)?;
    if !rel_loc.z.is_finite() || rel_loc.z >= 0.0 {
        return None;
    }
    let capsule = read_checked::<usize>(actor + engine::character::offsets::CAPSULE_COMPONENT)
        .filter(|c| *c != 0)?;
    let scale: FVector =
        read_checked(capsule + engine::scene_component::offsets::RELATIVE_SCALE3_D)?;
    let drop = (-rel_loc.z) * scale.z;
    (drop.is_finite() && drop > 0.0).then_some(drop)
}

/// Do centro do personagem até o topo (ou os pés), em cm. Só leitura.
pub(super) fn half_height(actor: ObjectPtr) -> Option<f32> {
    let capsule = read_checked::<usize>(actor + engine::character::offsets::CAPSULE_COMPONENT)
        .filter(|c| *c != 0)?;
    let half: f32 =
        read_checked(capsule + engine::capsule_component::offsets::CAPSULE_HALF_HEIGHT)?;
    let scale: FVector =
        read_checked(capsule + engine::scene_component::offsets::RELATIVE_SCALE3_D)?;
    let height = half * scale.z;
    (height.is_finite() && height > 0.0).then_some(height)
}

/// Move o ator (`K2_SetActorLocationAndRotation`, sem varredura).
pub(super) fn set_pose_now(
    engine: &Engine,
    actor: ObjectPtr,
    position: Vec3,
    yaw: f32,
    teleport: bool,
) -> Result<bool> {
    let mut frame = engine.frame(&engine::actor::functions::K2_SET_ACTOR_LOCATION_AND_ROTATION)?;
    frame.set("NewLocation", fvector(position))?;
    frame.set(
        "NewRotation",
        FRotator {
            pitch: 0.0,
            yaw,
            roll: 0.0,
        },
    )?;
    frame.set_bool("bSweep", false)?;
    frame.set_bool("bTeleport", teleport)?;
    // SAFETY: game thread; o chamador conferiu que o ator está vivo.
    unsafe { engine.invoke(actor, &mut frame) };
    frame.get_bool("ReturnValue")
}

/// Vira o controle (e com ele a câmera) para `yaw` (`Controller.SetControlRotation`). Game
/// thread; controle vivo (conferido pelo chamador).
pub(super) fn set_control_yaw_now(engine: &Engine, controller: ObjectPtr, yaw: f32) -> Result<()> {
    let mut frame = engine.frame(&engine::controller::functions::SET_CONTROL_ROTATION)?;
    frame.set(
        "NewRotation",
        FRotator {
            pitch: 0.0,
            yaw,
            roll: 0.0,
        },
    )?;
    // SAFETY: game thread; o chamador conferiu que o controle está vivo.
    unsafe { engine.invoke(controller, &mut frame) };
    Ok(())
}

/// Lê o corpo e o visual do personagem local.
pub(super) fn capture_look_now(
    engine: &Engine,
    actor: ObjectPtr,
) -> Result<Option<CreatedCharacter>> {
    use phoenix::avatar_presets_manager::{FULL_NAME, functions};

    let manager = cdo(engine, FULL_NAME)?;
    let mut load = engine.frame(&functions::LOAD_AVATAR_PRESET_DEFINITIONS_FROM_SAVE_GAME_DB)?;
    load.set("Actor", actor)?;
    // SAFETY: game thread; o jogo preenche os parâmetros de saída no próprio quadro.
    unsafe { engine.invoke(manager, &mut load) };
    if !load.get_bool("ReturnValue")? {
        return Ok(None);
    }
    let gender = server_gender(load.get::<u8>("OutGender")?);
    let definitions = load.raw("OutPresetNames")?.to_vec();
    if definitions.len() != TMAP_SIZE {
        bail!(
            "OutPresetNames com {} bytes (esperado TMap)",
            definitions.len()
        );
    }

    let mut names = engine.frame(&functions::GET_AVATAR_PRESET_NAMES)?;
    names.set_raw("AvatarPresetDefinitions", &definitions)?;
    // SAFETY: game thread; o mapa repassado é o que o próprio jogo acabou de preencher.
    unsafe { engine.invoke(manager, &mut names) };
    let pairs = read_u8_name_map(names.raw("ReturnValue")?)?;

    let mut presets = Vec::new();
    for (key, name) in pairs {
        let Some(slot) = AvatarSlot::from_game_index(key) else {
            debug!(key, "slot de visual desconhecido ignorado");
            continue;
        };
        // SAFETY: FName lido do mapa do jogo; o pool foi validado em Engine::init.
        let Some(text) = (unsafe { engine.names.resolve(name) }) else {
            continue;
        };
        if text != "None" {
            presets.push(AvatarPreset { slot, name: text });
        }
    }
    debug!(
        presets = ?presets.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
        ?gender,
        "visual lido do jogo"
    );
    Ok((!presets.is_empty()).then_some(CreatedCharacter {
        gender,
        look: CharacterLook { presets },
    }))
}

// ----- bonecos -----

fn transform(position: Vec3, yaw: f32, scale: f32) -> FTransform {
    let [x, y, z, w] = yaw_quat(yaw);
    let s = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    FTransform {
        rotation: FQuat { x, y, z, w },
        translation: fvector(position),
        _pad_0x1c: [0; 4],
        scale3_d: FVector { x: s, y: s, z: s },
        _pad_0x2c: [0; 4],
    }
}

/// Cria um boneco: `BeginDeferredActorSpawnFromClass` → desliga a IA → `FinishSpawningActor`.
///
/// Antes de terminar o spawn, se o ator for um `Pawn`, escrevemos `AutoPossessAI = Disabled`
/// e `AIControllerClass = nullptr`: o boneco não ganha cérebro próprio (quem o move somos nós).
pub(super) fn spawn_now(
    engine: &Engine,
    world_context: ObjectPtr,
    class: ObjectPtr,
    position: Vec3,
    yaw: f32,
    scale: f32,
    collision: bool,
) -> Result<ObjectPtr> {
    use engine::gameplay_statics::{FULL_NAME, functions};

    let statics = cdo(engine, FULL_NAME)?;
    let spawn_transform = transform(position, yaw, scale);
    let mut begin = engine.frame(&functions::BEGIN_DEFERRED_ACTOR_SPAWN_FROM_CLASS)?;
    begin.set("WorldContextObject", world_context)?;
    begin.set("ActorClass", class)?;
    begin.set("SpawnTransform", spawn_transform)?;
    begin.set::<u8>(
        "CollisionHandlingOverride",
        ESpawnActorCollisionHandlingMethod::AlwaysSpawn.0,
    )?;
    begin.set::<usize>("Owner", 0)?;
    // SAFETY: game thread; contexto e classe conferidos vivos pelo chamador.
    unsafe { engine.invoke(statics, &mut begin) };
    let actor: ObjectPtr = begin.get("ReturnValue")?;
    if actor == 0 {
        bail!("BeginDeferredActorSpawnFromClass devolveu nulo");
    }

    if let Some(pawn) = engine.find_class(engine::pawn::FULL_NAME)
        // SAFETY: `actor` acabou de ser criado pela engine; `pawn` é um UClass do GObjects.
        && unsafe { engine.is_a(actor, pawn) }
    {
        // SAFETY: game thread; `actor` é um APawn recém-criado (ainda não terminou o spawn),
        // e os offsets vêm do SDK gerado (`Pawn.AutoPossessAI` u8, `Pawn.AIControllerClass`
        // ponteiro).
        unsafe {
            write::<u8>(
                actor + engine::pawn::offsets::AUTO_POSSESS_AI,
                EAutoPossessAI::Disabled.0,
            );
            write::<usize>(actor + engine::pawn::offsets::AI_CONTROLLER_CLASS, 0);
        }
    }

    let mut finish = engine.frame(&functions::FINISH_SPAWNING_ACTOR)?;
    finish.set("Actor", actor)?;
    finish.set("SpawnTransform", spawn_transform)?;
    // SAFETY: game thread; `actor` veio do Begin acima.
    unsafe { engine.invoke(statics, &mut finish) };
    let finished: ObjectPtr = finish.get("ReturnValue")?;
    if finished == 0 {
        bail!("FinishSpawningActor devolveu nulo");
    }
    set_collision_now(engine, finished, collision)?;
    stop_physics_now(engine, finished)?;
    Ok(finished)
}

/// Spawnt einen rein visuellen Besen (`AFlyingBroom`-Prop) für einen fliegenden Remote-Spieler.
///
/// Deaktiviert Kollision, Physik, AI, Tick und `FlyingBroomMovementComponent`, damit der Besen
/// kein Eigenleben entwickelt und 100 % crashsicher exakt unter dem Remote-Puppet mitfliegt.
pub(super) fn spawn_broom_prop_now(
    engine: &Engine,
    world_context: ObjectPtr,
    class: ObjectPtr,
    position: Vec3,
    yaw: f32,
) -> Result<ObjectPtr> {
    let broom = spawn_now(engine, world_context, class, position, yaw, 1.0, false)?;
    // Tick auf dem Besen abschalten (stoppt DismountTimeline / Audio / Flight-Update).
    if let Ok(mut tick) = engine.frame(&engine::actor::functions::SET_ACTOR_TICK_ENABLED)
        && tick.set_bool("bEnabled", false).is_ok()
    {
        // SAFETY: game thread; broom vivo.
        unsafe { engine.invoke(broom, &mut tick) };
    }
    // Falls vorhanden, `FlyingBroomMovementComponent` deaktivieren.
    if let Ok(mc) = component_now(engine, broom, "Phoenix.FlyingBroomMovementComponent")
        && mc != 0
        && engine.is_live(mc)
    {
        if let Ok(mut tick) =
            engine.frame(&engine::actor_component::functions::SET_COMPONENT_TICK_ENABLED)
            && tick.set_bool("bEnabled", false).is_ok()
        {
            // SAFETY: game thread; mc vivo.
            unsafe { engine.invoke(mc, &mut tick) };
        }
        if let Ok(mut deact) = engine.frame(&engine::actor_component::functions::DEACTIVATE) {
            // SAFETY: game thread; mc vivo.
            unsafe { engine.invoke(mc, &mut deact) };
        }
    }
    let _ = set_actor_hidden_now(engine, broom, is_cinematic_hidden());
    Ok(broom)
}

/// Prüft (nur lesend), ob `actor` eine `Phoenix.FlyingBroom`-Instanz ist.
pub(super) fn is_flying_broom(engine: &Engine, actor: ObjectPtr) -> bool {
    let Some(broom_class) = engine.find_class("Phoenix.FlyingBroom") else {
        return false;
    };
    // SAFETY: `is_a` prüft Speicherlesungen; `broom_class` kommt aus GObjects.
    engine.is_live(actor) && unsafe { engine.is_a(actor, broom_class) }
}

/// Ermittelt den Reittier-Flag (`MOUNT_THESTRAL`, `MOUNT_GRAPHORN` oder `MOUNT_HIPPOGRIFF`) für
/// ein echtes Kreaturen-Reittier anhand seiner UE4-Klassenhierarchie. Gibt `None` zurück für alle
/// Nicht-Reittier-Pawns (Pause-/Field-Guide-3D-Bühne, Karte, Schlösserknacken, Teleskop)!
pub(super) fn detect_creature_mount_flag(engine: &Engine, mount_actor: ObjectPtr) -> Option<u16> {
    if !engine.is_live(mount_actor) {
        return None;
    }
    let class = read_checked::<UObjectBase>(mount_actor)
        .map(|h| h.class_private as ObjectPtr)
        .unwrap_or(0);
    let names = engine.class_chain_names(class);
    crate::game::creature_mount_flag_for_class_chain(names.iter().map(String::as_str))
}

/// Spawnt ein rein visuelles, KI-deaktiviertes Reittier (`Hippogreif`, `Thestral`, `Graphorn`)
/// ohne Kollision und ohne eigenen AIController für einen reitenden Mitspieler.
pub(super) fn spawn_mount_prop_now(
    engine: &Engine,
    world_context: ObjectPtr,
    class: ObjectPtr,
    position: Vec3,
    yaw: f32,
) -> Result<ObjectPtr> {
    let mount = spawn_now(engine, world_context, class, position, yaw, 1.0, false)?;
    stop_npc_ai_now(engine, mount);
    let _ = set_native_damage_now(engine, mount, false);
    if let Ok(mut tick) = engine.frame(&engine::actor::functions::SET_ACTOR_TICK_ENABLED)
        && tick.set_bool("bEnabled", false).is_ok()
    {
        // SAFETY: game thread; mount vivo.
        unsafe { engine.invoke(mount, &mut tick) };
    }
    let _ = set_actor_hidden_now(engine, mount, is_cinematic_hidden());
    Ok(mount)
}

pub(super) fn set_collision_now(engine: &Engine, actor: ObjectPtr, enabled: bool) -> Result<()> {
    let mut frame = engine.frame(&engine::actor::functions::SET_ACTOR_ENABLE_COLLISION)?;
    frame.set_bool("bNewActorEnableCollision", enabled)?;
    // SAFETY: game thread; ator vivo (conferido pelo chamador).
    unsafe { engine.invoke(actor, &mut frame) };
    Ok(())
}

pub(super) fn destroy_now(engine: &Engine, actor: ObjectPtr) -> Result<()> {
    stop_npc_ai_now(engine, actor);
    let mut frame = engine.frame(&engine::actor::functions::K2_DESTROY_ACTOR)?;
    // SAFETY: game thread; ator vivo (conferido pelo chamador).
    unsafe { engine.invoke(actor, &mut frame) };
    Ok(())
}

/// Nome interno (índice, número) de um objeto, para saber se a memória ainda é dele. Só leitura.
pub(super) fn object_name(object: ObjectPtr) -> Option<(u32, u32)> {
    let name = read_checked::<UObjectBase>(object)?.name_private;
    Some((name.comparison_index, name.number))
}

/// Schlüssel für geladene Animationen: entweder nach Monster-Archetype (z. B. `BP_Troll_Forest_C`,
/// damit Monster mit geteiltem `Biped_Skeleton` eigene Clips wie `Trl_*` bekommen) oder nach Skelett.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum ClipKey {
    Archetype(String),
    Skeleton(ObjectPtr),
}

/// Gecachte Animation inkl. FName-Identität, damit nach UE4-GC/Sublevel-Streaming kein
/// recyceltes UObject an derselben Speicheradresse an `PlayAnimation` übergeben wird.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct CachedClip {
    pub ptr: ObjectPtr,
    pub name: (u32, u32),
}

/// Animações já localizadas, por arquétipo ou esqueleto.
pub(super) type Clips = HashMap<(ClipKey, Clip), CachedClip>;

/// Prüft strikt, ob ein gecachter Clip noch exakt dieselbe lebende `UAnimSequence` ist
/// (und optional zum erwarteten Skelett gehört) — schützt vor UObject-Pointer-Recycling nach GC.
pub(super) fn is_valid_clip(
    engine: &Engine,
    clip: CachedClip,
    expected_skeleton: Option<ObjectPtr>,
) -> bool {
    if !engine.is_live(clip.ptr) {
        return false;
    }
    if object_name(clip.ptr) != Some(clip.name) {
        return false;
    }
    let Some(anim_class) = engine.find_class(engine::anim_sequence::FULL_NAME) else {
        return false;
    };
    // SAFETY: `clip.ptr` wurde gerade über `is_live` + `object_name` geprüft; `anim_class` aus GObjects.
    if !unsafe { engine.is_a(clip.ptr, anim_class) } {
        return false;
    }
    if let Some(expected) = expected_skeleton {
        if !engine.is_live(expected) || clip_skeleton(clip.ptr) != Some(expected) {
            return false;
        }
    }
    true
}

/// Esqueleto do modelo que o ator usa agora. Só leitura.
pub(super) fn skeleton_of(actor: ObjectPtr) -> Option<ObjectPtr> {
    let mesh = pointer(actor, engine::character::offsets::MESH)?;
    mesh_skeleton(mesh)
}

/// Diagnose-Hilfe: liefert `(mesh_ptr, skeletal_mesh_ptr, skeleton_ptr)` für einen Actor.
pub(super) fn skeleton_debug(actor: ObjectPtr) -> (usize, usize, usize) {
    let mesh = pointer(actor, engine::character::offsets::MESH).unwrap_or(0);
    let sm = if mesh != 0 {
        pointer(mesh, engine::skinned_mesh_component::offsets::SKELETAL_MESH).unwrap_or(0)
    } else {
        0
    };
    let sk = if sm != 0 {
        pointer(sm, engine::skeletal_mesh::offsets::SKELETON).unwrap_or(0)
    } else {
        0
    };
    (mesh, sm, sk)
}

/// Sucht auf der Game-Thread alle `USkeletalMeshComponent`s eines Actors, falls `ACharacter.Mesh`
/// kein `SkeletalMesh` hat (z. B. bestimmte Monster-Blueprints).
pub(super) fn find_mesh_with_skeleton_now(engine: &Engine, actor: ObjectPtr) -> Option<ObjectPtr> {
    if let Some(primary) = pointer(actor, engine::character::offsets::MESH)
        .filter(|p| engine.is_live(*p))
        && mesh_skeleton(primary).is_some()
    {
        return Some(primary);
    }
    let comp_class = engine.find_class(engine::skeletal_mesh_component::FULL_NAME)?;
    let arr = TL_GET_COMPONENTS_BY_CLASS_FRAME.with(|slot| -> Option<RawArray> {
        let mut guard = slot.borrow_mut();
        if guard.as_ref().is_none_or(|f| !f.is_function_valid(engine)) {
            *guard = engine
                .frame(&engine::actor::functions::K2_GET_COMPONENTS_BY_CLASS)
                .ok();
        }
        let frame = guard.as_mut()?;
        // KEIN `frame.reset()`: `ReturnValue` (`TArray<UActorComponent*>`) bleibt erhalten, damit
        // UE4 den vorigen Array-Puffer beim nächsten Aufruf leckfrei freigibt.
        frame.set("ComponentClass", comp_class).ok()?;
        // SAFETY: game thread; actor vivo.
        unsafe { engine.invoke(actor, frame) };
        frame.get("ReturnValue").ok()
    })?;
    let count = usize::try_from(arr.num).ok()?.min(32);
    for i in 0..count {
        let ptr = read_checked::<usize>(arr.data + i * 8).unwrap_or(0);
        if ptr != 0 && engine.is_live(ptr) && mesh_skeleton(ptr).is_some() {
            return Some(ptr);
        }
    }
    None
}

/// Esqueleto para o qual a animação foi feita. Só leitura.
pub(super) fn clip_skeleton(clip: ObjectPtr) -> Option<ObjectPtr> {
    pointer(clip, engine::animation_asset::offsets::SKELETON)
}

fn mesh_skeleton(mesh: ObjectPtr) -> Option<ObjectPtr> {
    pointer(mesh, engine::skinned_mesh_component::offsets::SKELETAL_MESH)
        .and_then(|model| pointer(model, engine::skeletal_mesh::offsets::SKELETON))
}

fn pointer(object: usize, offset: usize) -> Option<usize> {
    read_checked::<usize>(object + offset).filter(|p| *p != 0)
}

/// Zähler für Diagnose: wie oft eine Animation (neu) gestartet wurde.
static PLAY_STARTS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Gibt alle 10 s aus, wie oft Animationen gestartet wurden (sollte klein sein, nicht hunderte).
pub(super) fn log_play_starts_periodically() {
    static LAST: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
    let now = std::time::Instant::now();
    let Ok(mut last) = LAST.lock() else { return };
    match *last {
        Some(t) if now.duration_since(t) < Duration::from_secs(10) => {}
        _ => {
            let n = PLAY_STARTS.swap(0, std::sync::atomic::Ordering::Relaxed);
            if last.is_some() && n > 0 {
                info!(starts_10s = n, "Animations-Starts (Diagnose)");
            }
            *last = Some(now);
        }
    }
}

/// Animação para o arquétipo/esqueleto, com a mais parecida quando falta a pedida.
fn clip_for(
    clips: &Clips,
    archetype: Option<&str>,
    skeleton: ObjectPtr,
    wanted: Clip,
) -> Option<(Clip, CachedClip)> {
    let order: &[Clip] = match wanted {
        Clip::Walk => &[Clip::Walk, Clip::Jog],
        Clip::Jog | Clip::Sprint => &[Clip::Sprint, Clip::Jog, Clip::Walk],
        Clip::BroomFly => &[Clip::BroomFly, Clip::Fall],
        Clip::Dodge => &[Clip::Dodge, Clip::Sprint, Clip::Jog],
        Clip::CrouchIdle => &[Clip::CrouchIdle, Clip::Idle],
        Clip::CrouchWalk => &[Clip::CrouchWalk, Clip::Walk, Clip::Jog],
        Clip::MountRide => &[Clip::MountRide, Clip::BroomFly, Clip::Idle],
        _ => &[],
    };
    if let Some(arch) = archetype {
        let key = ClipKey::Archetype(arch.to_owned());
        if let Some(found) = std::iter::once(&wanted)
            .chain(order)
            .chain(&[Clip::Idle])
            .find_map(|clip| Some((*clip, *clips.get(&(key.clone(), *clip))?)))
        {
            return Some(found);
        }
    }
    let sk_key = ClipKey::Skeleton(skeleton);
    // Monster (z. B. Troll auf Biped_Skeleton) sollen keine Menschen-Animationen bekommen,
    // solange ihre eigenen Clips noch nicht geladen sind.
    if let Some(arch) = archetype {
        let a = arch.to_ascii_lowercase();
        if !(a.contains("student") || a.contains("vendor") || a.contains("npc")) {
            return None;
        }
    }
    std::iter::once(&wanted)
        .chain(order)
        .chain(&[Clip::Idle])
        .find_map(|clip| Some((*clip, *clips.get(&(sk_key.clone(), *clip))?)))
}

/// `EManagedVisibilityPriority::Highest`.
pub(super) const HIGHEST_VISIBILITY_PRIORITY: u8 = 15;

/// Como vestir um boneco.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Dress {
    /// Como a classe nasce.
    AsIs,
    /// Visual criado por um jogador.
    Look(LookSpec),
    /// Personagem do jogo (`LeonaPeck`) ou corpo pronto (`BodyMale001`).
    Character(String),
}

/// Corpo pronto do jogo para quem não tem visual (valores de `EGenderEnum`: 1 = feminino).
pub(super) fn default_body(gender: Option<u8>) -> &'static str {
    match gender {
        Some(1) => "BodyFemale001",
        _ => "BodyMale001",
    }
}

/// Componente do ator pela classe (0 se não houver).
fn component_now(engine: &Engine, actor: ObjectPtr, class_full: &str) -> Result<ObjectPtr> {
    let class = engine
        .find_class(class_full)
        .with_context(|| format!("{class_full} não encontrada"))?;
    let mut frame = engine.frame(&engine::actor::functions::GET_COMPONENT_BY_CLASS)?;
    frame.set("ComponentClass", class)?;
    // SAFETY: game thread; ator vivo (conferido pelo chamador).
    unsafe { engine.invoke(actor, &mut frame) };
    frame.get("ReturnValue")
}

/// Veste o boneco. O carregamento das peças é assíncrono, por conta do jogo.
pub(super) fn dress_now(engine: &Engine, actor: ObjectPtr, dress: &Dress) -> Result<()> {
    use arcantia_sdk::customizablecharacter::customizable_character_component as ccc;

    if *dress == Dress::AsIs {
        return Ok(());
    }
    let component = component_now(engine, actor, ccc::FULL_NAME)?;
    if component == 0 {
        bail!("o ator não aceita personagem (sem CustomizableCharacterComponent)");
    }
    let name = match dress {
        Dress::AsIs => return Ok(()),
        Dress::Look(look) => return dress_look_now(engine, actor, component, look),
        Dress::Character(name) if name.starts_with("Body") => {
            let _ = load_body_now(engine, component, name, true, true)?;
            return Ok(());
        }
        Dress::Character(name) => name,
    };
    // SAFETY: game thread (contrato do módulo).
    let id = unsafe { engine.make_name(name) }?;
    let mut set = engine.frame(&ccc::functions::SET_CHARACTER_ID)?;
    set.set("InRegistryID", id)?;
    let mut reload = engine.frame(&ccc::functions::RELOAD_CHARACTER)?;
    // SAFETY: game thread; o componente pertence ao ator vivo.
    unsafe {
        engine.invoke(component, &mut set);
        engine.invoke(component, &mut reload);
    }
    Ok(())
}

/// Prüft per `UCustomizableCharacterComponent::IsLoading()` (reiner Read-Only-Check), ob ein
/// asynchroner `ReloadCharacter()`-Mesh-Tausch noch läuft. Verhindert zu frühes `PlayAnimation`
/// (T-Pose-Schutz z. B. bei langsameren SSDs).
pub(super) fn is_character_loading_now(engine: &Engine, actor: ObjectPtr) -> bool {
    use arcantia_sdk::customizablecharacter::customizable_character_component as ccc;

    let Ok(component) = component_now(engine, actor, ccc::FULL_NAME) else {
        return false;
    };
    if component == 0 || !engine.is_live(component) {
        return false;
    }
    let Ok(mut frame) = engine.frame(&ccc::functions::IS_LOADING) else {
        return false;
    };
    // SAFETY: game thread; component ist eine lebende UCustomizableCharacterComponent;
    // IsLoading() liest nur drei interne Lade-Felder ohne Nebeneffekte.
    unsafe { engine.invoke(component, &mut frame) };
    frame.get_bool("ReturnValue").unwrap_or(false)
}

/// Mostra o boneco. O jogo esconde os NPCs que o sistema de população dele não criou e ignora
/// `SetActorHiddenInGame`: quem decide é o pedido de maior prioridade neste gerenciador.
fn show_now(engine: &Engine, actor: ObjectPtr) -> Result<()> {
    use arcantia_sdk::utilitiesruntime::managed_state_component::{FULL_NAME, functions};

    let manager = cdo(engine, FULL_NAME)?;
    let mut frame = engine.frame(&functions::BP_START_SETTING_HIDDEN_PRIORITIZED)?;
    frame.set("Actor", actor)?;
    frame.set_bool("IsHidden", false)?;
    frame.set::<u8>("Priority", HIGHEST_VISIBILITY_PRIORITY)?;
    frame.set("Provider", actor)?;
    // SAFETY: game thread; função estática chamada no CDO; ator vivo (conferido pelo chamador).
    unsafe { engine.invoke(manager, &mut frame) };
    Ok(())
}

/// Sperrfenster nach `FastTravelTeleportToXYZ`: Während des Fast-Travel-Ladebildschirms
/// suspendiert Hogwarts Legacy das UE4-Async-Loading (`SuspendAsyncLoading`). Ein synchrones
/// `LoadClassAsset_Blocking` oder `bForceSync` crasht dann sofort mit
/// `Cannot Flush Async Loading while async loading is suspended`.
static FAST_TRAVEL_UNTIL: std::sync::Mutex<Option<std::time::Instant>> =
    std::sync::Mutex::new(None);

/// Markiert einen gestarteten Fast-Travel für 6 Sekunden als aktiv.
pub(super) fn mark_fast_travel() {
    let until = std::time::Instant::now() + Duration::from_secs(6);
    if let Ok(mut g) = FAST_TRAVEL_UNTIL.lock() {
        *g = Some(match *g {
            Some(prev) if prev > until => prev,
            _ => until,
        });
    }
}

/// `true`, solange das Fast-Travel-Sperrfenster läuft (thread-safe, ohne Game-Thread).
pub(super) fn in_fast_travel_window() -> bool {
    FAST_TRAVEL_UNTIL
        .lock()
        .ok()
        .and_then(|g| *g)
        .is_some_and(|until| std::time::Instant::now() < until)
}

/// Prüft auf der Game-Thread sowohl das lokale Sperrfenster als auch direkt
/// `FastTravelManager.IsFastTravelling()`. Verlängert das Fenster automatisch um 2 s,
/// solange das Spiel noch reist.
pub(super) fn is_fast_traveling_now(engine: &Engine) -> bool {
    if let Some(manager) = engine.first_instance(phoenix::fast_travel_manager::FULL_NAME)
        && engine.is_live(manager)
        && let Ok(mut frame) = engine.frame(&phoenix::fast_travel_manager::functions::IS_FAST_TRAVELLING)
    {
        // SAFETY: game thread; manager vivo.
        unsafe { engine.invoke(manager, &mut frame) };
        if frame.get_bool("ReturnValue").unwrap_or(false) {
            let until = std::time::Instant::now() + Duration::from_secs(2);
            if let Ok(mut g) = FAST_TRAVEL_UNTIL.lock() {
                *g = Some(match *g {
                    Some(prev) if prev > until => prev,
                    _ => until,
                });
            }
            return true;
        }
    }
    in_fast_travel_window()
}

/// Prüft auf der Game-Thread direkt den echten Engine-Reisezustand (`FastTravelManager.IsFastTravelling()`
/// oder ein aktives `LOADING_WIDGET` im Viewport) — **ohne** `in_fast_travel_window()`, damit auch
/// das Ende einer Karten-Schnellreise (`M`, Übergang `true -> false`) in `InWorld` erkannt wird!
pub(super) fn query_in_game_fast_travel_now(
    engine: &Engine,
    loading_widgets: &[ObjectPtr],
) -> bool {
    if let Some(manager) = engine.first_instance(phoenix::fast_travel_manager::FULL_NAME)
        && engine.is_live(manager)
        && let Ok(mut frame) =
            engine.frame(&phoenix::fast_travel_manager::functions::IS_FAST_TRAVELLING)
    {
        // SAFETY: game thread; manager vivo.
        unsafe { engine.invoke(manager, &mut frame) };
        if frame.get_bool("ReturnValue").unwrap_or(false) {
            return true;
        }
    }
    if !loading_widgets.is_empty()
        && let Ok(mut frame) = engine.frame(&umg::user_widget::functions::IS_IN_VIEWPORT)
    {
        for &widget in loading_widgets {
            if widget != 0 && engine.is_live(widget) {
                frame.reset();
                // SAFETY: game thread; widget vivo.
                unsafe { engine.invoke(widget, &mut frame) };
                if frame.get_bool("ReturnValue").unwrap_or(false) {
                    return true;
                }
            }
        }
    }
    false
}

/// Carrega a classe de um blueprint pelo caminho (`/Game/.../BP_X.BP_X_C`). Trava o jogo
/// enquanto lê do disco na primeira vez; depois só devolve a já carregada.
pub(super) fn load_class_now(engine: &Engine, path: &str) -> Result<ObjectPtr> {
    use engine::kismet_system_library::{FULL_NAME, functions};
    /// `TSoftClassPtr`: `FWeakObjectPtr` (8), etiqueta (4 + 4) e `FSoftObjectPath` (0x18).
    const PATH_OFFSET: usize = 0x10;

    if is_fast_traveling_now(engine) {
        bail!("FastTravel aktiv — LoadClassAsset_Blocking für {path} zurückgestellt");
    }

    let library = cdo(engine, FULL_NAME)?;
    let text = UeString::new(path);
    let mut make = engine.frame(&functions::MAKE_SOFT_CLASS_PATH)?;
    make.set("PathString", text.as_fstring())?;
    // SAFETY: game thread; função estática no CDO; `text` vive até o fim da chamada.
    unsafe { engine.invoke(library, &mut make) };
    let soft_path = make.raw("ReturnValue")?.to_vec();

    let mut load = engine.frame(&functions::LOAD_CLASS_ASSET_BLOCKING)?;
    let mut soft = vec![0u8; load.size_of("AssetClass")?];
    if soft.len() != PATH_OFFSET + soft_path.len() {
        bail!("TSoftClassPtr com tamanho inesperado ({})", soft.len());
    }
    // Referência fraca vazia: índice -1.
    soft[..4].copy_from_slice(&(-1i32).to_le_bytes());
    soft[PATH_OFFSET..].copy_from_slice(&soft_path);
    load.set_raw("AssetClass", &soft)?;
    // SAFETY: game thread; função estática no CDO; o parâmetro é uma cópia sem dono (o
    // caminho não tem subobjeto, então não há texto alocado).
    unsafe { engine.invoke(library, &mut load) };
    let class: ObjectPtr = load.get("ReturnValue")?;
    if class == 0 {
        bail!("{path} não existe nesta versão do jogo");
    }
    Ok(class)
}

/// Lädt ein einzelnes Asset (`/Game/.../Name.Name`, z. B. eine `UAnimSequence`) synchron über
/// `KismetSystemLibrary.LoadAsset_Blocking`. Nie während aktivem Fast-Travel aufrufen.
pub(super) fn load_asset_now(engine: &Engine, path: &str) -> Result<ObjectPtr> {
    use engine::kismet_system_library::{FULL_NAME, functions};
    /// `TSoftObjectPtr`: `FWeakObjectPtr` (8), etiqueta (4 + 4) und `FSoftObjectPath` (0x18).
    const PATH_OFFSET: usize = 0x10;

    if is_fast_traveling_now(engine) {
        bail!("FastTravel aktiv — LoadAsset_Blocking für {path} zurückgestellt");
    }

    let library = cdo(engine, FULL_NAME)?;
    let text = UeString::new(path);
    let mut make = engine.frame(&functions::MAKE_SOFT_OBJECT_PATH)?;
    make.set("PathString", text.as_fstring())?;
    // SAFETY: game thread; statische Funktion auf CDO; `text` lebt bis nach invoke.
    unsafe { engine.invoke(library, &mut make) };
    let soft_path = make.raw("ReturnValue")?.to_vec();

    let mut load = engine.frame(&functions::LOAD_ASSET_BLOCKING)?;
    let mut soft = vec![0u8; load.size_of("Asset")?];
    if soft.len() != PATH_OFFSET + soft_path.len() {
        bail!("TSoftObjectPtr mit unerwarteter Größe ({})", soft.len());
    }
    soft[..4].copy_from_slice(&(-1i32).to_le_bytes());
    soft[PATH_OFFSET..].copy_from_slice(&soft_path);
    load.set_raw("Asset", &soft)?;
    // SAFETY: game thread; statische Funktion auf CDO.
    unsafe { engine.invoke(library, &mut load) };
    let asset: ObjectPtr = load.get("ReturnValue")?;
    if asset == 0 {
        bail!("{path} konnte nicht geladen werden");
    }
    Ok(asset)
}

/// Vertikaler Boden-Trace (`KismetSystemLibrary.LineTraceSingle`) von `pos.z + 350` bis
/// `pos.z - 1500` cm, damit Map-Objekte (Truhen, Feuerstellen, Props) exakt auf dem Terrain
/// stehen statt in der Luft zu schweben. Game thread.
pub(super) fn trace_ground_z_now(
    engine: &Engine,
    world_context: ObjectPtr,
    pos: Vec3,
) -> Option<f32> {
    use engine::kismet_system_library::{FULL_NAME, functions};

    // FHitResult-Layout aus Engine_struct.h:
    //   0x18..0x24: ImpactPoint (FVector: x, y, z)
    //   0x5d:       Bit 0 = bBlockingHit
    const IMPACT_Z_OFFSET: usize = 0x20;
    const BLOCKING_BIT_OFFSET: usize = 0x5d;

    if !engine.is_live(world_context) {
        return None;
    }
    let library = cdo(engine, FULL_NAME).ok()?;
    let mut frame = engine.frame(&functions::LINE_TRACE_SINGLE).ok()?;
    let start_z = pos.z + 350.0;
    let end_z = pos.z - 1500.0;
    frame.set("WorldContextObject", world_context).ok()?;
    frame
        .set("Start", fvector(Vec3::new(pos.x, pos.y, start_z)))
        .ok()?;
    frame
        .set("End", fvector(Vec3::new(pos.x, pos.y, end_z)))
        .ok()?;
    frame.set::<u8>("TraceChannel", 0).ok()?;
    frame.set_bool("bTraceComplex", false).ok()?;
    frame.set::<u8>("DrawDebugType", 0).ok()?;
    frame.set_bool("bIgnoreSelf", true).ok()?;
    // SAFETY: game thread; CDO & world_context lebendig; ActorsToIgnore ist null-initialisiertes
    // leeres TArray, OutHit ist ein Zeroed-Struct-Buffer im CallFrame.
    unsafe { engine.invoke(library, &mut frame) };
    if !frame.get_bool("ReturnValue").unwrap_or(false) {
        return None;
    }
    let hit = frame.raw("OutHit").ok()?;
    if hit.len() <= BLOCKING_BIT_OFFSET || (hit[BLOCKING_BIT_OFFSET] & 1) == 0 {
        return None;
    }
    let z = f32::from_le_bytes(hit[IMPACT_Z_OFFSET..IMPACT_Z_OFFSET + 4].try_into().ok()?);
    (z.is_finite() && z >= end_z && z <= start_z).then_some(z)
}

/// Leva o jogador para longe com o teleporte do jogo, que espera o chão carregar antes de
/// soltar o personagem.
pub(super) fn travel_now(
    engine: &Engine,
    manager: ObjectPtr,
    actor: ObjectPtr,
    position: Vec3,
    yaw: f32,
) -> Result<()> {
    mark_fast_travel();
    let mut frame =
        engine.frame(&phoenix::fast_travel_manager::functions::FAST_TRAVEL_TELEPORT_TO_XYZ)?;
    frame.set("X", position.x)?;
    frame.set("Y", position.y)?;
    frame.set("Z", position.z)?;
    let mut turn = engine.frame(&engine::actor::functions::K2_SET_ACTOR_ROTATION)?;
    turn.set(
        "NewRotation",
        FRotator {
            pitch: 0.0,
            yaw,
            roll: 0.0,
        },
    )?;
    turn.set_bool("bTeleportPhysics", true)?;
    // SAFETY: game thread; gerenciador e ator vivos (conferidos pelo chamador).
    unsafe {
        engine.invoke(manager, &mut frame);
        engine.invoke(actor, &mut turn);
    }
    Ok(())
}

/// Laufender Animations-Cache `(mesh_ptr, mesh_name, skeletal_mesh_ptr) -> (clip_ptr, clip_name)`.
/// Enthält auch den `USkeletalMesh*`-Asset-Pointer, damit nach einem asynchronen
/// `CustomizableCharacterComponent::ReloadCharacter()` (z. B. Meister-Alchemistin Ilda)
/// sofort erkannt wird, dass das Mesh getauscht wurde — sonst bliebe der NPC in T-Pose.
static PLAYING: std::sync::Mutex<
    Option<HashMap<(usize, (u32, u32), usize), (usize, (u32, u32))>>,
> = std::sync::Mutex::new(None);

/// Leert den Animations-Cache (z. B. nach Fast-Travel / Weltwechsel).
pub(super) fn clear_playing_cache() {
    if let Ok(mut g) = PLAYING.lock()
        && let Some(m) = g.as_mut()
    {
        m.clear();
    }
}

/// Invalidiert den laufenden Animations-Cache für einen einzelnen Actor (z. B. bei jedem neuen
/// Zauber-Cast, damit die Cast-Animation garantiert ab Frame 0 neu abgespielt wird).
pub(super) fn reset_playing_for_actor(actor: ObjectPtr) {
    let Some(mesh) = pointer(actor, engine::character::offsets::MESH) else {
        return;
    };
    if let Ok(mut g) = PLAYING.lock()
        && let Some(m) = g.as_mut()
    {
        m.retain(|&(m_ptr, _, _), _| m_ptr != mesh);
    }
}

const SKEL_SET_ANIMATION: arcantia_sdk::FunctionRef = arcantia_sdk::FunctionRef {
    full_name: "Function Engine.SkeletalMeshComponent.SetAnimation",
    owner: "Engine.SkeletalMeshComponent",
    name: "SetAnimation",
    signature: "void SetAnimation(struct UAnimationAsset* NewAnimToPlay)",
    flags: "Final|Native|Public|BlueprintCallable",
};

const SKEL_SET_POSITION: arcantia_sdk::FunctionRef = arcantia_sdk::FunctionRef {
    full_name: "Function Engine.SkeletalMeshComponent.SetPosition",
    owner: "Engine.SkeletalMeshComponent",
    name: "SetPosition",
    signature: "void SetPosition(float InPos, bool bFireNotifies)",
    flags: "Final|Native|Public|BlueprintCallable",
};

/// Liest die echte Abspieldauer einer `UAnimSequence` aus `UAnimSequenceBase::SequenceLength`
/// (`+0x90`) und `RateScale` (`+0x94`), damit die Cast-Animation vollständig bis zum Ende
/// ausgespielt wird und unmittelbar vor dem letzten Standframe weich in `Idle` zurückwechselt.
pub(super) fn cast_anim_duration(anim: ObjectPtr, play_rate: f32) -> Option<Duration> {
    const OFF_SEQUENCE_LENGTH: usize = 0x90;
    const OFF_RATE_SCALE: usize = 0x94;
    let seq_len = read_checked::<f32>(anim + OFF_SEQUENCE_LENGTH)?;
    if !seq_len.is_finite() || seq_len <= 0.15 {
        return None;
    }
    let rate_scale = read_checked::<f32>(anim + OFF_RATE_SCALE)
        .filter(|r| r.is_finite() && r.abs() > 0.1)
        .map(f32::abs)
        .unwrap_or(1.0);
    let effective_rate = (rate_scale * play_rate.max(0.25)).max(0.25);
    let real_secs = (seq_len / effective_rate - 0.035).clamp(0.55, 1.85);
    Some(Duration::from_secs_f32(real_secs))
}

/// Prüft, ob eine `UAnimSequence` eine echte Vollkörper-Animation ist (`AdditiveAnimType == 0`,
/// Offset `0x150` laut `Engine_classes.h`) und mindestens `min_frames` Frames hat (`NumFrames`
/// an Offset `0xa8`). Additive Clips bleiben im `AnimationSingleNode`-Modus sonst unsichtbar!
pub(super) fn is_fullbody_anim(anim: ObjectPtr, min_frames: i32) -> bool {
    const OFF_NUM_FRAMES: usize = 0xa8;
    const OFF_ADDITIVE_TYPE: usize = 0x150;
    let additive = read_checked::<u8>(anim + OFF_ADDITIVE_TYPE).unwrap_or(1);
    let frames = read_checked::<i32>(anim + OFF_NUM_FRAMES).unwrap_or(0);
    additive == 0 && frames >= min_frames
}

/// Toca a animação do boneco. `false` = nenhuma serve no modelo (visual ainda carregando, ou
/// criatura sem animações localizadas).
fn play_clip_now(
    engine: &Engine,
    mesh: ObjectPtr,
    archetype: Option<&str>,
    clips: &Clips,
    wanted: Clip,
    rate: f32,
) -> Result<bool> {
    use engine::skeletal_mesh_component::{functions, offsets};
    /// `EAnimationMode::AnimationSingleNode`.
    const SINGLE_NODE: u8 = 1;

    // Crash-Schutz (Minidump HogwartsLegacy+0x3af3958):
    // Nur den exakt im Minidump beobachteten korrupten TArray-Zustand (Data == 0, Num != 0)
    // abfangen, ohne normale Monster-/Puppet-Meshes auszubremsen.
    let linked_data = read_checked::<usize>(mesh + offsets::LINKED_INSTANCES).unwrap_or(0);
    let linked_num = read_checked::<i32>(mesh + offsets::LINKED_INSTANCES + 8).unwrap_or(0);
    if linked_data == 0 && linked_num != 0 {
        debug!(mesh, linked_num, "play_clip übersprungen (korrupte LinkedInstances)");
        return Ok(false);
    }

    let Some(mesh_name) = object_name(mesh) else {
        return Ok(false);
    };
    let skel_mesh_ptr =
        read_checked::<usize>(mesh + engine::skinned_mesh_component::offsets::SKELETAL_MESH)
            .unwrap_or(0);
    let Some(skeleton) = mesh_skeleton(mesh).filter(|sk| engine.is_live(*sk)) else {
        return Ok(false);
    };
    let Some((kind, cached_clip)) = clip_for(clips, archetype, skeleton, wanted) else {
        return Ok(false);
    };
    // Harter Schutz gegen UObject-Recycling nach GC/Sublevel-Streaming (Minidump +0x5580a53):
    // Clip muss exakt dieselbe lebende UAnimSequence mit passendem Skelett sein!
    if !is_valid_clip(engine, cached_clip, Some(skeleton)) {
        debug!(
            archetype = archetype.unwrap_or("player"),
            clip = cached_clip.ptr,
            "play_clip übersprungen (Clip nach GC/Sublevel ungültig oder recycelt)"
        );
        return Ok(false);
    }
    let clip = cached_clip.ptr;
    // Sicherstellen, dass bPauseAnims aus ist, sonst bleibt das Monster eingefroren.
    let pause_bf = offsets::B_PAUSE_ANIMS;
    if let Some(byte) = read_checked::<u8>(mesh + pause_bf.offset)
        && (byte & pause_bf.mask()) != 0
    {
        // SAFETY: game thread; mesh vivo.
        unsafe { write::<u8>(mesh + pause_bf.offset, byte & !pause_bf.mask()) };
    }
    let looping = !matches!(kind, Clip::Cast | Clip::Dodge);
    // Eigener Cache: welche Animation läuft auf welchem Mesh. `AnimationData` wird von
    // PlayAnimation in der Shipping-Version nicht aktualisiert -> ohne Cache würde die
    // Animation bei jeder Bewegung neu gestartet (Monster frieren im 1. Frame ein / gleiten).
    let mesh_key = (mesh, mesh_name, skel_mesh_ptr);
    let clip_val = (clip, cached_clip.name);
    let cached = PLAYING
        .lock()
        .ok()
        .and_then(|g| g.as_ref().and_then(|m| m.get(&mesh_key).copied()));
    let mode = read_checked::<u8>(mesh + offsets::ANIMATION_MODE);
    let is_playing_now = engine
        .frame(&functions::IS_PLAYING)
        .ok()
        .and_then(|mut f| {
            // SAFETY: game thread; mesh vivo.
            unsafe { engine.invoke(mesh, &mut f) };
            f.get_bool("ReturnValue").ok()
        })
        .unwrap_or(true);

    if cached != Some(clip_val) || mode != Some(SINGLE_NODE) || (looping && !is_playing_now) {
        if let Ok(mut g) = PLAYING.lock() {
            let m = g.get_or_insert_with(HashMap::new);
            if m.len() > 512 {
                m.clear();
            }
            m.insert(mesh_key, clip_val);
        }
        PLAY_STARTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if let Ok(mut tick) =
            engine.frame(&engine::actor_component::functions::SET_COMPONENT_TICK_ENABLED)
        {
            if tick.set_bool("bEnabled", true).is_ok() {
                // SAFETY: game thread; mesh vivo.
                unsafe { engine.invoke(mesh, &mut tick) };
            }
        }
        // Verhindert, dass UE4 beim Wechsel der SingleNode-Animation für 1 Frame auf die steife
        // Reference-Pose ("steht wie ein Baum") zurückspringt!
        if read_checked::<u8>(mesh + offsets::B_INITIALIZE_ANIMATION_WITH_REF_POSE) == Some(1) {
            // SAFETY: game thread; lebendes USkeletalMeshComponent; 1-Byte-Bool aus SDK.
            unsafe { write::<u8>(mesh + offsets::B_INITIALIZE_ANIMATION_WITH_REF_POSE, 0) };
        }

        let single_inst =
            read_checked::<usize>(mesh + offsets::ANIM_SCRIPT_INSTANCE).unwrap_or(0);
        let already_single_node =
            mode == Some(SINGLE_NODE) && single_inst != 0 && engine.is_live(single_inst);

        if already_single_node
            && let Ok(mut sa) = engine.frame(&SKEL_SET_ANIMATION)
            && sa.set("NewAnimToPlay", clip).is_ok()
        {
            // Nahtloser Wechsel auf der bestehenden `UAnimSingleNodeInstance` OHNE
            // `InitializeAnimScriptInstance(true)` -> 0 Frames Reference-Pose!
            // SAFETY: game thread; mesh vivo.
            unsafe { engine.invoke(mesh, &mut sa) };
            if let Ok(mut sp) = engine.frame(&SKEL_SET_POSITION)
                && sp.set::<f32>("InPos", 0.0).is_ok()
                && sp.set_bool("bFireNotifies", false).is_ok()
            {
                // SAFETY: game thread; mesh vivo.
                unsafe { engine.invoke(mesh, &mut sp) };
            }
            if let Ok(mut pace) = engine.frame(&functions::SET_PLAY_RATE)
                && pace.set("Rate", rate).is_ok()
            {
                // SAFETY: game thread; mesh vivo.
                unsafe { engine.invoke(mesh, &mut pace) };
            }
            if let Ok(mut pl) = engine.frame(&functions::PLAY)
                && pl.set_bool("bLooping", looping).is_ok()
            {
                // SAFETY: game thread; mesh vivo.
                unsafe { engine.invoke(mesh, &mut pl) };
            }
        } else {
            let mut play = engine.frame(&functions::PLAY_ANIMATION)?;
            play.set("NewAnimToPlay", clip)?;
            play.set_bool("bLooping", looping)?;
            // SAFETY: game thread; malha viva do boneco.
            unsafe { engine.invoke(mesh, &mut play) };

            let playing_after = engine
                .frame(&functions::IS_PLAYING)
                .ok()
                .and_then(|mut f| {
                    // SAFETY: game thread; mesh vivo.
                    unsafe { engine.invoke(mesh, &mut f) };
                    f.get_bool("ReturnValue").ok()
                })
                .unwrap_or(false);
            let mode_after = engine
                .frame(&functions::GET_ANIMATION_MODE)
                .ok()
                .and_then(|mut f| {
                    // SAFETY: game thread; mesh vivo.
                    unsafe { engine.invoke(mesh, &mut f) };
                    f.get::<u8>("ReturnValue").ok()
                })
                .unwrap_or(0);

            if !playing_after || mode_after != SINGLE_NODE {
                if mode_after != SINGLE_NODE
                    && let Ok(mut sm) = engine.frame(&functions::SET_ANIMATION_MODE)
                    && sm.set::<u8>("InAnimationMode", SINGLE_NODE).is_ok()
                {
                    // SAFETY: game thread; mesh vivo.
                    unsafe { engine.invoke(mesh, &mut sm) };
                }
                if let Ok(mut ov) = engine.frame(&functions::OVERRIDE_ANIMATION_DATA)
                    && ov.set("InAnimToPlay", clip).is_ok()
                    && ov.set_bool("bIsLooping", looping).is_ok()
                    && ov.set_bool("bIsPlaying", true).is_ok()
                    && ov.set::<f32>("Position", 0.0).is_ok()
                    && ov.set::<f32>("PlayRate", rate).is_ok()
                {
                    // SAFETY: game thread; mesh vivo.
                    unsafe { engine.invoke(mesh, &mut ov) };
                }
                if let Ok(mut pl) = engine.frame(&functions::PLAY)
                    && pl.set_bool("bLooping", looping).is_ok()
                {
                    // SAFETY: game thread; mesh vivo.
                    unsafe { engine.invoke(mesh, &mut pl) };
                }
            }
        }
        let mode_after = read_checked::<u8>(mesh + offsets::ANIMATION_MODE).unwrap_or(0);

        let tag = format!("{}:{:?}", archetype.unwrap_or("player"), kind);
        static LOGGED_TAGS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
        let first = LOGGED_TAGS
            .lock()
            .map(|mut v| {
                if v.contains(&tag) {
                    false
                } else {
                    v.push(tag.clone());
                    true
                }
            })
            .unwrap_or(false);
        if first {
            // SAFETY: skeleton und clip wurden vorab mit `is_live` validiert.
            let sk_name = unsafe { engine.name_of(skeleton) }.unwrap_or_default();
            // SAFETY: `clip` ist ein lebendiges Animations-UObject.
            let clip_name = unsafe { engine.name_of(clip) }.unwrap_or_default();
            let final_playing = engine
                .frame(&functions::IS_PLAYING)
                .ok()
                .and_then(|mut f| {
                    // SAFETY: game thread; `mesh` ist lebendig.
                    unsafe { engine.invoke(mesh, &mut f) };
                    f.get_bool("ReturnValue").ok()
                });
            info!(
                archetype = archetype.unwrap_or("player"),
                skeleton = %sk_name,
                clip = %clip_name,
                mode_after,
                playing = ?final_playing,
                "PlayAnimation aktiv"
            );
        }
    }
    let mut pace = engine.frame(&functions::SET_PLAY_RATE)?;
    pace.set("Rate", rate)?;
    // SAFETY: game thread; malha viva do boneco.
    unsafe { engine.invoke(mesh, &mut pace) };
    Ok(true)
}

/// Mantém o boneco visível e animado. Atores que não são `Character` só ficam visíveis.
pub(super) fn apply_motion_now(
    engine: &Engine,
    actor: ObjectPtr,
    archetype: Option<&str>,
    motion: PuppetMotion,
    clips: &Clips,
) -> bool {
    if !is_cinematic_hidden() {
        let hidden = engine::actor::offsets::B_HIDDEN;
        if read_checked::<u8>(actor + hidden.offset).is_some_and(|b| b & hidden.mask() != 0)
            && let Err(e) = show_now(engine, actor)
        {
            debug!("mostrar boneco: {e:#}");
        }
    }
    let Some(character) = engine.find_class(engine::character::FULL_NAME) else {
        return true;
    };
    // SAFETY: `actor` está vivo (conferido pelo chamador); `character` é UClass do GObjects.
    if !unsafe { engine.is_a(actor, character) } {
        return true;
    }
    if is_character_loading_now(engine, actor) {
        return false;
    }
    let component = |offset: usize| {
        read_checked::<usize>(actor + offset).filter(|p| *p != 0 && engine.is_live(*p))
    };
    if let Some(mesh) = find_mesh_with_skeleton_now(engine, actor)
        .or_else(|| component(engine::character::offsets::MESH))
    {
        // Vor PlayAnimation sicherstellen, dass AblAbilityComponent+0xf8 nicht mehr auf die
        // alte AnimInstance zeigt (die durch SingleNode zerstört wird).
        clear_abl_cached_ptr_now(engine, actor, false);
        match play_clip_now(engine, mesh, archetype, clips, motion.clip, motion.rate) {
            Ok(true) => return true,
            Ok(false) => {}
            Err(e) => debug!("animação do boneco: {e:#}"),
        }
    }
    let Some(cmc) = component(engine::character::offsets::CHARACTER_MOVEMENT) else {
        return true;
    };
    // SAFETY: game thread; `cmc` é o UCharacterMovementComponent vivo do ator; offsets do SDK
    // (`MovementComponent.Velocity` FVector, `CharacterMovementComponent.MovementMode` u8).
    unsafe {
        write::<FVector>(
            cmc + engine::movement_component::offsets::VELOCITY,
            fvector(motion.velocity),
        );
        write::<u8>(
            cmc + engine::character_movement_component::offsets::MOVEMENT_MODE,
            motion.movement_mode,
        );
    }
    true
}

/// Beseitigt den Dangling-Pointer in `UAblAbilityComponent + 0xf8` auf gespawnten Puppets.
///
/// Forensik-Beweis aus 3 Minidumps (`+0x1a47670`, `+0x3af3958`, `+0x56bf8b0`):
/// 1. `PlayAnimation` (SingleNode) zerstört die ursprüngliche `AnimInstance`, aber
///    `UAblAbilityComponent` (`UNPC_Component + 0x10e8` in Build 1.0.2206568) behält an `+0xf8`
///    den alten Raw-Pointer (obwohl der `FWeakObjectPtr` an `+0xf0` abgelaufen ist).
/// 2. Beim späteren NPC-Suspend (`+0x2c7d127 -> +0x1a6f5f0 -> +0x1a47670`) prüft das Spiel
///    nur `[abl + 0xf8] != 0` OHNE `+0xf0`-IsValid-Check und schreibt `0x01` an `[ptr + 0xa9]`.
/// 3. Zeigt der freigegebene Pointer auf unmapped Memory -> Crash `+0x1a47670`.
///    Wurde der Speicher an ein `USkeletalMeshComponent` neu vergeben -> das `0x01`-Byte trifft
///    exakt `+0x771` (`LinkedInstances.ArrayNum = 0x100 = 256` bei `Data = NULL`) ->
///    GC-Crash `+0x3af3958` oder PreDestroy-Crash `+0x56bf8b0`.
fn clear_abl_cached_ptr_now(engine: &Engine, actor: ObjectPtr, stop_abilities: bool) {
    use arcantia_sdk::FunctionRef;

    const ABL_CLASS: &str = "AbleCore.AblAbilityComponent";
    const ABL_WEAK_OFFSET: usize = 0xf0;
    const ABL_CACHED_PTR_OFFSET: usize = 0xf8;
    const ABL_CANCEL_ALL: FunctionRef = FunctionRef {
        full_name: "Function AbleCore.AblAbilityComponent.CancelAllAbilities",
        owner: "AbleCore.AblAbilityComponent",
        name: "CancelAllAbilities",
        signature: "void CancelAllAbilities(enum class EAblAbilityTaskResult ResultToUse, bool bHideActor)",
        flags: "Final|Native|Public|BlueprintCallable",
    };
    const ABL_SET_IGNORE: FunctionRef = FunctionRef {
        full_name: "Function AbleCore.AblAbilityComponent.SetIgnorePlayAbility",
        owner: "AbleCore.AblAbilityComponent",
        name: "SetIgnorePlayAbility",
        signature: "void SetIgnorePlayAbility(bool bFlag)",
        flags: "Final|Native|Public|BlueprintCallable",
    };

    let Ok(abl) = component_now(engine, actor, ABL_CLASS) else {
        return;
    };
    if abl == 0 || !engine.is_live(abl) {
        return;
    }
    if stop_abilities {
        if let Ok(mut cancel) = engine.frame(&ABL_CANCEL_ALL)
            && cancel.set::<u8>("ResultToUse", 2).is_ok()
            && cancel.set_bool("bHideActor", false).is_ok()
        {
            // SAFETY: game thread; abl vivo.
            unsafe { engine.invoke(abl, &mut cancel) };
        }
        if let Ok(mut ignore) = engine.frame(&ABL_SET_IGNORE)
            && ignore.set_bool("bFlag", true).is_ok()
        {
            // SAFETY: game thread; abl vivo.
            unsafe { engine.invoke(abl, &mut ignore) };
        }
        if let Ok(mut tick) =
            engine.frame(&engine::actor_component::functions::SET_COMPONENT_TICK_ENABLED)
            && tick.set_bool("bEnabled", false).is_ok()
        {
            // SAFETY: game thread; abl vivo.
            unsafe { engine.invoke(abl, &mut tick) };
        }
        if let Ok(mut deact) = engine.frame(&engine::actor_component::functions::DEACTIVATE) {
            // SAFETY: game thread; abl vivo.
            unsafe { engine.invoke(abl, &mut deact) };
        }
    }

    let old_ptr = read_checked::<usize>(abl + ABL_CACHED_PTR_OFFSET).unwrap_or(0);
    if old_ptr != 0 {
        // SAFETY: game thread; `abl` ist nachweislich ein lebender `UAblAbilityComponent`.
        // Sowohl `0x142c7d12e` als auch `0x141a3a6f6` prüfen `[abl + 0xf8] == 0` und
        // überspringen den Schreibzugriff sicher.
        unsafe {
            write::<i32>(abl + ABL_WEAK_OFFSET, -1);
            write::<i32>(abl + ABL_WEAK_OFFSET + 4, 0);
            write::<usize>(abl + ABL_CACHED_PTR_OFFSET, 0);
        }
        static LOGGED_ABL_CLEAR: std::sync::atomic::AtomicBool =
            std::sync::atomic::AtomicBool::new(false);
        if !LOGGED_ABL_CLEAR.swap(true, std::sync::atomic::Ordering::Relaxed) {
            info!(
                abl = format_args!("0x{abl:x}"),
                old_ptr = format_args!("0x{old_ptr:x}"),
                "AblAbilityComponent +0xf0/+0xf8 genullt (Fix für +0x1a47670 / +0x3af3958 / +0x56bf8b0)"
            );
        }
    }
}

/// Deaktiviert auf gespawnten NPC-/Monster-Puppets die interne Hogwarts-Legacy-KI
/// (`UAblAbilityComponent`, `UBehaviorTreeComponent`, `UNPC_Component`, Perception).
fn stop_npc_ai_now(engine: &Engine, actor: ObjectPtr) {
    use arcantia_sdk::FunctionRef;

    const NPC_COMPONENT_CLASS: &str = "Phoenix.NPC_Component";
    const BT_CLASS: &str = "AIModule.BehaviorTreeComponent";
    const BRAIN_STOP_LOGIC: FunctionRef = FunctionRef {
        full_name: "Function AIModule.BrainComponent.StopLogic",
        owner: "AIModule.BrainComponent",
        name: "StopLogic",
        signature: "void StopLogic(struct FString Reason)",
        flags: "Native|Public|BlueprintCallable",
    };

    let disable_comp = |comp: ObjectPtr| {
        if comp == 0 || !engine.is_live(comp) {
            return;
        }
        if let Ok(mut tick) =
            engine.frame(&engine::actor_component::functions::SET_COMPONENT_TICK_ENABLED)
            && tick.set_bool("bEnabled", false).is_ok()
        {
            // SAFETY: game thread; comp vivo.
            unsafe { engine.invoke(comp, &mut tick) };
        }
        if let Ok(mut deact) = engine.frame(&engine::actor_component::functions::DEACTIVATE) {
            // SAFETY: game thread; comp vivo.
            unsafe { engine.invoke(comp, &mut deact) };
        }
    };

    clear_abl_cached_ptr_now(engine, actor, true);

    if let Ok(bt) = component_now(engine, actor, BT_CLASS)
        && bt != 0
        && engine.is_live(bt)
    {
        if let Ok(mut stop) = engine.frame(&BRAIN_STOP_LOGIC) {
            let reason = UeString::new("Arcantia");
            if stop.set("Reason", reason.as_fstring()).is_ok() {
                // SAFETY: game thread; bt vivo; reason vive até o fim da chamada.
                unsafe { engine.invoke(bt, &mut stop) };
            }
        }
        disable_comp(bt);
    }

    if let Ok(npc_comp) = component_now(engine, actor, NPC_COMPONENT_CLASS)
        && npc_comp != 0
        && engine.is_live(npc_comp)
    {
        disable_comp(npc_comp);

        static LOGGED_ONCE: std::sync::atomic::AtomicBool =
            std::sync::atomic::AtomicBool::new(false);
        if !LOGGED_ONCE.swap(true, std::sync::atomic::Ordering::Relaxed) {
            info!("NPC_Component + AblAbilityComponent auf gespawntem Puppet deaktiviert");
        }
    }

    if let Some(npc_cls) = engine.find_class(phoenix::npc_character::FULL_NAME)
        // SAFETY: actor vivo; npc_cls aus GObjects.
        && unsafe { engine.is_a(actor, npc_cls) }
    {
        if let Ok(mut perc) =
            engine.frame(&phoenix::npc_character::functions::DISABLE_PERCEPTION)
            && perc.set("i_caller", actor).is_ok()
        {
            // SAFETY: game thread; actor vivo.
            unsafe { engine.invoke(actor, &mut perc) };
        }
    }

    if engine.is_live(actor)
        && let Ok(mut tick) = engine.frame(&engine::actor::functions::SET_ACTOR_TICK_ENABLED)
        && tick.set_bool("bEnabled", false).is_ok()
    {
        // SAFETY: game thread; actor vivo.
        unsafe { engine.invoke(actor, &mut tick) };
    }
}

/// Desliga a física própria do boneco: quem o move somos nós.
pub(super) fn stop_physics_now(engine: &Engine, actor: ObjectPtr) -> Result<()> {
    stop_npc_ai_now(engine, actor);
    let class = engine::character_movement_component::FULL_NAME;
    let component = component_now(engine, actor, class)?;
    if component == 0 {
        return Ok(());
    }
    let mut frame =
        engine.frame(&engine::actor_component::functions::SET_COMPONENT_TICK_ENABLED)?;
    frame.set_bool("bEnabled", false)?;
    // SAFETY: game thread; componente do ator recém-criado.
    unsafe { engine.invoke(component, &mut frame) };
    Ok(())
}

// ----- vida -----

/// Estado de vida do personagem no jogo (`ObjectStateInfo`). 0 = o ator não tem.
fn state_info_now(engine: &Engine, actor: ObjectPtr) -> Result<ObjectPtr> {
    use phoenix::base_character::{FULL_NAME, functions};

    let class = engine
        .find_class(FULL_NAME)
        .with_context(|| format!("{FULL_NAME} não encontrada"))?;
    // SAFETY: ator vivo (conferido pelo chamador); `class` é um UClass do GObjects.
    if !unsafe { engine.is_a(actor, class) } {
        return Ok(0);
    }
    let mut frame = engine.frame(&functions::GET_OBJECT_STATE_INFO)?;
    // SAFETY: game thread; ator vivo da classe dona da função.
    unsafe { engine.invoke(actor, &mut frame) };
    frame.get("ReturnValue")
}

/// Liga/desliga o dano do próprio jogo. Com ele desligado as reações continuam, mas a vida só
/// muda pelo servidor.
pub(super) fn set_native_damage_now(
    engine: &Engine,
    actor: ObjectPtr,
    enabled: bool,
) -> Result<()> {
    let info = state_info_now(engine, actor)?;
    if info == 0 {
        return Ok(());
    }
    let mut frame =
        engine.frame(&phoenix::object_state_info::functions::SET_INVULNERABLE_TO_DAMAGE)?;
    frame.set_bool("Invulnerable", !enabled)?;
    // SAFETY: game thread; `info` é o estado do ator vivo.
    unsafe { engine.invoke(info, &mut frame) };
    Ok(())
}

/// Põe a vida do ator em `fraction` (0 a 1) do máximo dele no jogo, no mínimo 1 ponto: quem
/// derrota alguém é [`kill_now`].
pub(super) fn set_health_now(engine: &Engine, actor: ObjectPtr, fraction: f32) -> Result<()> {
    use phoenix::object_state_info::functions;

    let info = state_info_now(engine, actor)?;
    if info == 0 {
        return Ok(());
    }
    let mut max = engine.frame(&functions::GET_MAX_HEALTH)?;
    // SAFETY: game thread; `info` é o estado do ator vivo.
    unsafe { engine.invoke(info, &mut max) };
    let max: f32 = max.get("ReturnValue")?;
    if !max.is_finite() || max <= 0.0 {
        bail!("vida máxima implausível: {max}");
    }
    let mut set = engine.frame(&functions::SET_HEALTH)?;
    set.set("Amount", (max * fraction.clamp(0.0, 1.0)).max(1.0))?;
    set.set_bool("bIndicateHUD", false)?;
    // SAFETY: idem.
    unsafe { engine.invoke(info, &mut set) };
    Ok(())
}

/// Derrota o boneco com a morte do próprio jogo. Criaturas têm a morte delas; pessoas
/// (`ragdoll`) ficariam de pé, então caem pela física. Ator que não é NPC some direto.
pub(super) fn kill_now(engine: &Engine, actor: ObjectPtr, ragdoll: bool) -> Result<()> {
    use phoenix::npc_character::{FULL_NAME, functions};

    let is_npc = engine
        .find_class(FULL_NAME)
        // SAFETY: ator vivo (conferido pelo chamador); a classe veio do GObjects.
        .is_some_and(|class| unsafe { engine.is_a(actor, class) });
    if !is_npc {
        return destroy_now(engine, actor);
    }
    set_native_damage_now(engine, actor, true)?;
    let mut frame = engine.frame(&functions::KILL)?;
    // SAFETY: game thread; `actor` é um ANPC_Character vivo.
    unsafe { engine.invoke(actor, &mut frame) };
    match pointer(actor, engine::character::offsets::MESH) {
        Some(mesh) if ragdoll && engine.is_live(mesh) => ragdoll_now(engine, mesh),
        _ => Ok(()),
    }
}

/// Solta o corpo na física, sem animação.
fn ragdoll_now(engine: &Engine, mesh: ObjectPtr) -> Result<()> {
    use engine::{primitive_component, skeletal_mesh_component as skeletal};

    let mut profile = engine.frame(&primitive_component::functions::SET_COLLISION_PROFILE_NAME)?;
    // SAFETY: game thread.
    let name = unsafe { engine.make_name("Ragdoll") }?;
    profile.set("InCollisionProfileName", name)?;
    let mut simulate = engine.frame(&skeletal::functions::SET_ALL_BODIES_SIMULATE_PHYSICS)?;
    simulate.set_bool("bNewSimulate", true)?;
    let mut blend = engine.frame(&skeletal::functions::SET_ALL_BODIES_PHYSICS_BLEND_WEIGHT)?;
    blend.set("PhysicsBlendWeight", 1.0f32)?;
    // SAFETY: game thread; malha viva (conferida pelo chamador).
    unsafe {
        engine.invoke(mesh, &mut profile);
        engine.invoke(mesh, &mut simulate);
        engine.invoke(mesh, &mut blend);
    }
    Ok(())
}

// ----- feitiços do jogador -----

/// Abre as travas e equipa os feitiços (`sync::loadout`). Ordem conferida no jogo: abrir a trava,
/// carregar os feitiços na varinha e só então pôr na barra.
pub(super) fn apply_loadout_now(
    engine: &Engine,
    player: ObjectPtr,
    ui_manager: ObjectPtr,
    loadout: &Loadout,
) -> Result<()> {
    use phoenix::{
        biped_player, lock_manager_interface as locks, quick_action_manager as bar,
        ui_manager as ui, wand_tool as wand,
    };

    if !engine.is_live(player) {
        bail!("o personagem local saiu do mundo");
    }
    if is_fast_traveling_now(engine) {
        bail!("FastTravel aktiv — Zauber-Loadout zurückgestellt");
    }
    if !loadout.announce {
        // O jogo enfileira um aviso de tela cheia por feitiço.
        const QUIET: Duration = Duration::from_secs(3);
        let notice = &phoenix::phoenix_hud_widget::functions::ON_ADD_SPECIAL_ITEM_NOTIFICATION;
        hooks::mute(engine.frame(notice)?.function, QUIET);
    }
    let manager = cdo(engine, locks::FULL_NAME)?;
    for unlock in &loadout.unlocks {
        // SAFETY: game thread (contrato do módulo).
        let id = unsafe { engine.make_name(unlock) }?;
        let mut frame = engine.frame(&locks::functions::UNLOCK)?;
        frame.set("LockId", id)?;
        // SAFETY: game thread; função estática chamada no CDO.
        unsafe { engine.invoke(manager, &mut frame) };
    }
    if engine.is_live(ui_manager) {
        let pre_before = engine
            .frame(&ui::functions::IS_IN_PRE_GAMEPLAY_STATE)
            .ok()
            .and_then(|mut f| {
                // SAFETY: game thread; ui_manager vivo.
                unsafe { engine.invoke(ui_manager, &mut f) };
                f.get_bool("ReturnValue").ok()
            });
        let frontend_before = engine
            .frame(&ui::functions::IS_IN_FRONTEND_LEVEL)
            .ok()
            .and_then(|mut f| {
                // SAFETY: game thread; ui_manager vivo.
                unsafe { engine.invoke(ui_manager, &mut f) };
                f.get_bool("ReturnValue").ok()
            });
        info!(
            pre_gameplay = ?pre_before,
            in_frontend = ?frontend_before,
            "UIManager-Zustand vor Entsperrung"
        );

        if let Ok(mut pre) = engine.frame(&ui::functions::SET_IN_PRE_GAMEPLAY_STATE) {
            if pre.set_bool("InPreGameplayState", false).is_ok() {
                // SAFETY: game thread; ui_manager vivo.
                unsafe { engine.invoke(ui_manager, &mut pre) };
            }
        }
        if let Ok(mut fe) = engine.frame(&ui::functions::SET_IN_FRONTEND_LEVEL) {
            if fe.set_bool("bInFrontend", false).is_ok() {
                // SAFETY: game thread; ui_manager vivo.
                unsafe { engine.invoke(ui_manager, &mut fe) };
            }
        }
        let mut tabs = engine.frame(&ui::functions::UNLOCK_ALL_PAUSE_MENU_TABS)?;
        // SAFETY: game thread; gerenciador vivo.
        unsafe { engine.invoke(ui_manager, &mut tabs) };
        unlock_map_now(engine, ui_manager, manager);

        if let Ok(mut lock) = engine.frame(&ui::functions::SET_TEMP_PAUSE_LOCK) {
            if lock.set_bool("pTempPauseLock", false).is_ok() {
                // SAFETY: game thread; ui_manager vivo.
                unsafe { engine.invoke(ui_manager, &mut lock) };
            }
        }
        if let Ok(mut trans) = engine.frame(&ui::functions::SET_IN_MENU_TRANSITION) {
            let ctx = UeString::new("");
            if trans.set_bool("pInMenuTransition", false).is_ok()
                && trans.set("pContext", ctx.as_fstring()).is_ok()
            {
                // SAFETY: game thread; ui_manager vivo; ctx vive até o fim da chamada.
                unsafe { engine.invoke(ui_manager, &mut trans) };
            }
        }
    }
    let wand_library = cdo(engine, wand::FULL_NAME)?;
    for function in [
        &wand::functions::LOAD_ALL_SLOTTED_SPELLS,
        &wand::functions::LOAD_ALL_ACCESSIBLE_SPELLS,
    ] {
        let mut load = engine.frame(function)?;
        load.set("InActor", player)?;
        // SAFETY: game thread; função estática no CDO; personagem vivo.
        unsafe { engine.invoke(wand_library, &mut load) };
    }
    // Alle wichtigen Mehrspieler-Zauber zusätzlich ASYNCHRON (`Async = true`, ohne
    // `FlushAsyncLoading`!) vorladen, damit auch ein Level-1-Charakter die Original-Effekte
    // höherstufiger Mitspieler-Zauber (z. B. Diffindo, Glacius, Bombarda) crashfrei im RAM hat.
    for spell_id in [
        "Confringo",
        "Incendio",
        "Diffindo",
        "Glacius",
        "Accio",
        "Levioso",
        "Depulso",
        "Descendo",
        "Flipendo",
        "Bombarda",
        "Expulso",
        "Expelliarmus",
        "ArrestoMomentum",
        "Stupefy",
        "Protego",
        "Revelio",
        "Lumos",
        "Reparo",
        "Disillusionment",
        "Crucio",
        "Imperius",
        "AvadaKedavra",
    ] {
        let _ = preload_spell_async_now(engine, player, spell_id);
    }
    let bar_library = cdo(engine, bar::FULL_NAME)?;
    let mut get = engine.frame(&bar::functions::GET)?;
    // SAFETY: game thread; função estática chamada no CDO.
    unsafe { engine.invoke(bar_library, &mut get) };
    let bar_manager: ObjectPtr = get.get("ReturnValue")?;
    if bar_manager == 0 || !engine.is_live(bar_manager) {
        bail!("QuickActionManager.Get() sem instância");
    }
    for slot in &loadout.slots {
        if slot.action == 0 {
            let name = UeString::new(&slot.spell);
            let mut put = engine.frame(&bar::functions::SLOT_SPELL_FROM_CODE)?;
            put.set("SpellID", name.as_fstring())?;
            put.set::<i32>("Slot", slot.slot.into())?;
            put.set::<i32>("Group", slot.group.into())?;
            // SAFETY: game thread; gerenciador vivo; `name` vive até o fim da chamada.
            unsafe { engine.invoke(bar_manager, &mut put) };
        } else {
            let item_name = UeString::new(&slot.spell);
            let variation = UeString::new("");
            let holder = UeString::new("ActorBackpack");
            let mut put = engine.frame(&bar::functions::UPDATE_SELECTED_ACTION_ITEM)?;
            put.set("ItemName", item_name.as_fstring())?;
            put.set("ItemVariation", variation.as_fstring())?;
            put.set::<u8>("ItemType", 0)?; // EUIQActionBarType::QuickAction_Spells
            put.set("ItemHolder", holder.as_fstring())?;
            put.set::<i32>("RequestedGroupIndex", slot.group.into())?;
            put.set::<i32>("Amount", 0)?;
            put.set::<i32>("RequestedMacroIndex", slot.slot.into())?;
            put.set::<i32>("Index", slot.action.into())?;
            // SAFETY: game thread; statische Methode auf CDO; FStrings leben bis nach invoke.
            unsafe { engine.invoke(bar_library, &mut put) };
        }
    }
    if !loadout.slots.is_empty()
        && let Ok(mut reload) = engine.frame(&wand::functions::LOAD_ALL_SLOTTED_SPELLS)
        && reload.set("InActor", player).is_ok()
    {
        // Nach dem Slotten alle geslotteten Zauber erneut in den Zauberstab laden.
        // SAFETY: game thread; statische Methode auf CDO; player vivo.
        unsafe { engine.invoke(wand_library, &mut reload) };
    }
    let mut shield = engine.frame(&biped_player::functions::SET_INVULNERABLE)?;
    shield.set_bool("bInInvulnerable", true)?;
    // SAFETY: game thread; `player` é o ABiped_Player vivo.
    unsafe { engine.invoke(player, &mut shield) };
    info!(
        travas = loadout.unlocks.len(),
        feiticos = ?loadout.slots,
        "travas e feitiços do servidor aplicados"
    );
    Ok(())
}

pub(super) const WAND_LOAD_SPELL_BY_NAME: arcantia_sdk::FunctionRef = arcantia_sdk::FunctionRef {
    full_name: "Function Phoenix.WandTool.LoadSpellByName",
    owner: "Phoenix.WandTool",
    name: "LoadSpellByName",
    signature: "bool LoadSpellByName(struct AActor* InActor, struct FString Spell, bool Async, bool HighPriority)",
    flags: "Final|Native|Static|Public|BlueprintCallable",
};

/// Lädt ein `ASpellTool`-Blueprint über das native, asynchrone Zauber-Streaming von Hogwarts Legacy
/// (`WandTool.LoadSpellByName(..., Async = true)`), komplett OHNE `LoadClassAsset_Blocking` /
/// `FlushAsyncLoading()` -> kann niemals während Sublevel-Streaming oder Fast-Travel crashen!
pub(super) fn preload_spell_async_now(
    engine: &Engine,
    player: ObjectPtr,
    spell_name: &str,
) -> bool {
    if player == 0 || !engine.is_live(player) || spell_name.is_empty() {
        return false;
    }
    let Ok(wand_lib) = cdo(engine, phoenix::wand_tool::FULL_NAME) else {
        return false;
    };
    let Ok(mut frame) = engine.frame(&WAND_LOAD_SPELL_BY_NAME) else {
        return false;
    };
    let spell_str = UeString::new(spell_name);
    if frame.set("InActor", player).is_err()
        || frame.set("Spell", spell_str.as_fstring()).is_err()
        || frame.set_bool("Async", true).is_err()
        || frame.set_bool("HighPriority", true).is_err()
    {
        return false;
    }
    // SAFETY: game thread; statische Methode auf WandTool-CDO; player lebt; spell_str lebt bis nach invoke.
    unsafe { engine.invoke(wand_lib, &mut frame) };
    frame.get_bool("ReturnValue").unwrap_or(false)
}

/// Schaltet die Weltkarte (`M` / `PAGE_MAP`) und das `MapSubSystem` auch ohne gespieltes
/// Story-Intro frei (`M_Intro3_Complete`, `ToggleMenuTab`, `SetHasIntroPlayed`,
/// `SetOverrideFIG01FTCheck`).
fn unlock_map_now(engine: &Engine, ui_manager: ObjectPtr, lock_manager: ObjectPtr) {
    use arcantia_sdk::FunctionRef;
    use phoenix::{lock_manager_interface as locks, ui_manager as ui};

    const MAP_SET_INTRO: FunctionRef = FunctionRef {
        full_name: "Function Phoenix.MapSubSystem.SetHasIntroPlayed",
        owner: "Phoenix.MapSubSystem",
        name: "SetHasIntroPlayed",
        signature: "void SetHasIntroPlayed(bool HasPlayed)",
        flags: "Final|Native|Public|BlueprintCallable",
    };
    const MAP_GET_INTRO: FunctionRef = FunctionRef {
        full_name: "Function Phoenix.MapSubSystem.GetHasIntroPlayed",
        owner: "Phoenix.MapSubSystem",
        name: "GetHasIntroPlayed",
        signature: "bool GetHasIntroPlayed()",
        flags: "Final|Native|Public|BlueprintCallable",
    };
    const MAP_OVERRIDE_FIG01: FunctionRef = FunctionRef {
        full_name: "Function Phoenix.MapSubSystem.SetOverrideFIG01FTCheck",
        owner: "Phoenix.MapSubSystem",
        name: "SetOverrideFIG01FTCheck",
        signature: "void SetOverrideFIG01FTCheck(bool pOverrideCheck)",
        flags: "Final|Native|Public|BlueprintCallable",
    };

    const STATS_CLASS: &str = "Phoenix.StatsManager";
    const STATS_ADD_NEW: FunctionRef = FunctionRef {
        full_name: "Function Phoenix.StatsManager.AddNewStat",
        owner: "Phoenix.StatsManager",
        name: "AddNewStat",
        signature: "bool AddNewStat(struct FName StatID, int32_t Value)",
        flags: "Final|Native|Static|Public|BlueprintCallable",
    };
    const STATS_SET: FunctionRef = FunctionRef {
        full_name: "Function Phoenix.StatsManager.SetStat",
        owner: "Phoenix.StatsManager",
        name: "SetStat",
        signature: "void SetStat(struct FName Key, int32_t Value)",
        flags: "Final|Native|Static|Public|BlueprintCallable",
    };
    const STATS_READ: FunctionRef = FunctionRef {
        full_name: "Function Phoenix.StatsManager.ReadStat",
        owner: "Phoenix.StatsManager",
        name: "ReadStat",
        signature: "int32_t ReadStat(struct FName Key)",
        flags: "Final|Native|Static|Public|BlueprintCallable",
    };

    // Disassembly-Beweis (`UIManager::FieldGuideMenuStart` @ 0x14346e665..0x14346e6a1):
    // Das Spiel prüft `StatsManager::StatExists("M_WEK_01_FieldGuideGiven") && ReadStat(...) != 0`
    // (NICHT LockManager!). Ist der Stat 0, springt es in "No Field Guide - Straight To Settings"
    // und sperrt Ausrüstung + Karte (`M`).
    let mut fg_stat_after: Option<i32> = None;
    if let Ok(stats_cdo) = cdo(engine, STATS_CLASS)
        // SAFETY: game thread; FNamePool in Engine::init validiert.
        && let Ok(stat_name) = unsafe { engine.make_name("M_WEK_01_FieldGuideGiven") }
    {
        if let Ok(mut add) = engine.frame(&STATS_ADD_NEW)
            && add.set("StatID", stat_name).is_ok()
            && add.set::<i32>("Value", 1).is_ok()
        {
            // SAFETY: game thread; statische Methode auf CDO.
            unsafe { engine.invoke(stats_cdo, &mut add) };
        }
        if let Ok(mut set) = engine.frame(&STATS_SET)
            && set.set("Key", stat_name).is_ok()
            && set.set::<i32>("Value", 1).is_ok()
        {
            // SAFETY: game thread; statische Methode auf CDO.
            unsafe { engine.invoke(stats_cdo, &mut set) };
        }
        fg_stat_after = engine.frame(&STATS_READ).ok().and_then(|mut f| {
            f.set("Key", stat_name).ok()?;
            // SAFETY: game thread; statische Methode auf CDO.
            unsafe { engine.invoke(stats_cdo, &mut f) };
            f.get::<i32>("ReturnValue").ok()
        });
    }

    // Zusätzlich alle 8 im Binary nachgewiesenen `MenuTab_*`- und Prolog-Locks im LockManager
    // öffnen (u. a. `MenuTab_Map`, geprüft in `UIManager::FieldGuideMenuStart` @ 0x14346e6de).
    for lock_name in [
        "M_WEK_01_FieldGuideGiven",
        "M_Intro3_Complete",
        "M_OLI_01_HogwartsExteriors",
        "BroomAvailable",
        "MenuTab_Challenges",
        "MenuTab_Character",
        "MenuTab_Collections",
        "MenuTab_Inventory",
        "MenuTab_Mail",
        "MenuTab_Map",
        "MenuTab_Quests",
        "MenuTab_Talents",
    ] {
        // SAFETY: game thread; FNamePool in Engine::init validiert.
        if let Ok(id) = unsafe { engine.make_name(lock_name) }
            && let Ok(mut frame) = engine.frame(&locks::functions::UNLOCK)
            && frame.set("LockId", id).is_ok()
        {
            // SAFETY: game thread; lock_manager ist CDO.
            unsafe { engine.invoke(lock_manager, &mut frame) };
        }
    }

    // Alle 9 Pause-/Handbuch-Tabs explizit einblenden (inkl. PAGE_MAP = 4).
    for page in 0u8..9u8 {
        if let Ok(mut tab) = engine.frame(&ui::functions::TOGGLE_MENU_TAB)
            && tab.set::<u8>("MenuPage", page).is_ok()
            && tab.set_bool("ShouldShow", true).is_ok()
        {
            // SAFETY: game thread; ui_manager vivo.
            unsafe { engine.invoke(ui_manager, &mut tab) };
        }
    }

    // MapSubSystem über UIManager holen und als „Intro abgeschlossen“ markieren.
    // ACHTUNG: Niemals `MapSubSystem.IsMapReady()` bei geschlossener Karte aufrufen —
    // `HogwartsLegacy.exe+0x34056c7` dereferenziert `ActiveMap` ohne NULL-Check!
    let map_sub: ObjectPtr = engine
        .frame(&ui::functions::GET_MAP_SUB_SYSTEM)
        .ok()
        .and_then(|mut f| {
            // SAFETY: game thread; ui_manager vivo.
            unsafe { engine.invoke(ui_manager, &mut f) };
            f.get("ReturnValue").ok()
        })
        .unwrap_or(0);
    if map_sub == 0 || !engine.is_live(map_sub) {
        debug!("MapSubSystem nicht verfügbar beim Freischalten der Karte");
        return;
    }

    let intro_before = engine.frame(&MAP_GET_INTRO).ok().and_then(|mut f| {
        // SAFETY: game thread; map_sub vivo.
        unsafe { engine.invoke(map_sub, &mut f) };
        f.get_bool("ReturnValue").ok()
    });
    if let Ok(mut set_intro) = engine.frame(&MAP_SET_INTRO)
        && set_intro.set_bool("HasPlayed", true).is_ok()
    {
        // SAFETY: game thread; map_sub vivo.
        unsafe { engine.invoke(map_sub, &mut set_intro) };
    }
    if let Ok(mut fig01) = engine.frame(&MAP_OVERRIDE_FIG01)
        && fig01.set_bool("pOverrideCheck", true).is_ok()
    {
        // SAFETY: game thread; map_sub vivo.
        unsafe { engine.invoke(map_sub, &mut fig01) };
    }
    let intro_after = engine.frame(&MAP_GET_INTRO).ok().and_then(|mut f| {
        // SAFETY: game thread; map_sub vivo.
        unsafe { engine.invoke(map_sub, &mut f) };
        f.get_bool("ReturnValue").ok()
    });
    info!(
        fg_stat_after = ?fg_stat_after,
        intro_before = ?intro_before,
        intro_after = ?intro_after,
        "Weltkarte / Handbuch / MapSubSystem freigeschaltet"
    );
}

/// Öffnet das Handbuch-/Einstellungsmenü sauber über `UIManager.FieldGuideMenuStart()` (F9).
/// Im Gegensatz zu `LoadFieldGuideScreen()` initialisiert `FieldGuideMenuStart()` auch die
/// 3D-Vorschau-Welt (`FieldGuideWorld`), sodass der Vorschau-Charakter nach Reisen nie NULL ist.
pub(super) fn open_pause_menu_now(
    engine: &Engine,
    player: ObjectPtr,
    ui_manager: ObjectPtr,
) -> Result<()> {
    use phoenix::ui_manager as ui;

    static LAST_F9: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
    let now = std::time::Instant::now();
    if let Ok(mut last) = LAST_F9.lock() {
        if last.is_some_and(|t| now.duration_since(t) < Duration::from_secs(2)) {
            debug!("F9 ignoriert (Cooldown 2 s gegen Mehrfach-Auslösung)");
            return Ok(());
        }
        *last = Some(now);
    }

    if is_fast_traveling_now(engine) {
        debug!("F9 ignoriert (FastTravel aktiv)");
        return Ok(());
    }
    if !engine.is_live(player) || !engine.is_live(ui_manager) {
        bail!("Spieler oder UIManager nicht mehr aktiv");
    }
    let in_pause = engine
        .frame(&ui::functions::IN_PAUSE_MODE)
        .ok()
        .and_then(|mut f| {
            // SAFETY: game thread; ui_manager vivo.
            unsafe { engine.invoke(ui_manager, &mut f) };
            f.get_bool("ReturnValue").ok()
        })
        .unwrap_or(false);
    let in_fg_trans = engine
        .frame(&ui::functions::IN_FIELD_GUIDE_MENU_TRANSITION)
        .ok()
        .and_then(|mut f| {
            // SAFETY: game thread; ui_manager vivo.
            unsafe { engine.invoke(ui_manager, &mut f) };
            f.get_bool("ReturnValue").ok()
        })
        .unwrap_or(false);
    if in_pause || in_fg_trans {
        debug!(in_pause, in_fg_trans, "F9 ignoriert (Menü bereits offen oder im Übergang)");
        return Ok(());
    }
    if let Ok(mut pre) = engine.frame(&ui::functions::SET_IN_PRE_GAMEPLAY_STATE) {
        if pre.set_bool("InPreGameplayState", false).is_ok() {
            // SAFETY: game thread; ui_manager vivo.
            unsafe { engine.invoke(ui_manager, &mut pre) };
        }
    }
    if let Ok(mut fe) = engine.frame(&ui::functions::SET_IN_FRONTEND_LEVEL) {
        if fe.set_bool("bInFrontend", false).is_ok() {
            // SAFETY: game thread; ui_manager vivo.
            unsafe { engine.invoke(ui_manager, &mut fe) };
        }
    }
    if let Ok(mut lock) = engine.frame(&ui::functions::SET_TEMP_PAUSE_LOCK) {
        if lock.set_bool("pTempPauseLock", false).is_ok() {
            // SAFETY: game thread; ui_manager vivo.
            unsafe { engine.invoke(ui_manager, &mut lock) };
        }
    }
    if let Ok(mut trans) = engine.frame(&ui::functions::SET_IN_MENU_TRANSITION) {
        let ctx = UeString::new("");
        if trans.set_bool("pInMenuTransition", false).is_ok()
            && trans.set("pContext", ctx.as_fstring()).is_ok()
        {
            // SAFETY: game thread; ui_manager vivo.
            unsafe { engine.invoke(ui_manager, &mut trans) };
        }
    }
    let mut tabs = engine.frame(&ui::functions::UNLOCK_ALL_PAUSE_MENU_TABS)?;
    // SAFETY: game thread; ui_manager vivo.
    unsafe { engine.invoke(ui_manager, &mut tabs) };

    let mut start = engine.frame(&ui::functions::FIELD_GUIDE_MENU_START)?;
    let _ = start.set::<u8>("PrePauseSeason", 0);
    // SAFETY: game thread; ui_manager vivo.
    unsafe { engine.invoke(ui_manager, &mut start) };
    info!("Handbuch-/Einstellungsmenü per F9 über UIManager.FieldGuideMenuStart geöffnet");
    Ok(())
}

pub(super) const UI_ADD_TICKER: arcantia_sdk::FunctionRef = arcantia_sdk::FunctionRef {
    full_name: "Function Phoenix.UIManager.AddTextTickerNotification",
    owner: "Phoenix.UIManager",
    name: "AddTextTickerNotification",
    signature: "void AddTextTickerNotification(struct FString NotificationText)",
    flags: "Final|Native|Static|Public|BlueprintCallable",
};
const UI_SHOW_OK_POPUP: arcantia_sdk::FunctionRef = arcantia_sdk::FunctionRef {
    full_name: "Function Phoenix.UIManager.ShowOkPopup",
    owner: "Phoenix.UIManager",
    name: "ShowOkPopup",
    signature: "struct UPopupScreen* ShowOkPopup(struct FString TitleString, struct FString DescriptionString, bool IsDescTranslated, bool bPausesTheGame, struct UUserWidget* ContentWidget, enum class EUIPopupPriority PopupPriority, bool bAutoCloseOnButtonPress, int32_t ZOrder)",
    flags: "Final|Native|Public|BlueprintCallable",
};
const UI_IS_POPUP_READY: arcantia_sdk::FunctionRef = arcantia_sdk::FunctionRef {
    full_name: "Function Phoenix.UIManager.IsPopupReady",
    owner: "Phoenix.UIManager",
    name: "IsPopupReady",
    signature: "bool IsPopupReady()",
    flags: "Final|Native|Public|BlueprintCallable",
};
const POPUP_SET_DESCRIPTION: arcantia_sdk::FunctionRef = arcantia_sdk::FunctionRef {
    full_name: "Function Phoenix.PopupScreen.SetPopupDescription",
    owner: "Phoenix.PopupScreen",
    name: "SetPopupDescription",
    signature: "void SetPopupDescription(struct FString DescriptionString, bool isTranslated)",
    flags: "Event|Public|BlueprintEvent",
};
const POPUP_CLOSE: arcantia_sdk::FunctionRef = arcantia_sdk::FunctionRef {
    full_name: "Function Phoenix.PopupScreen.ClosePopup",
    owner: "Phoenix.PopupScreen",
    name: "ClosePopup",
    signature: "void ClosePopup(int32_t CompletionActionIndex)",
    flags: "Final|Native|Public|BlueprintCallable",
};

/// Offset von `UPopupScreen::bPopupClosedEventSent` (laut `Phoenix_classes.h`, `0x3bb`).
const POPUP_CLOSED_EVENT_SENT_OFFSET: usize = 0x3bb;

/// Verifizierbares Handle auf ein geöffnetes natives `UPopupScreen` (inkl. `FName`-Identität
/// gegen UE4-Pointer-Recycling nach GC).
#[derive(Debug, Clone, Copy)]
pub(super) struct NativePopupHandle {
    pub ptr: ObjectPtr,
    pub name: (u32, u32),
}

/// Zeigt eine native Hogwarts-Legacy-Ticker-Benachrichtigung über
/// `Phoenix.UIManager.AddTextTickerNotification` (statische Native-Funktion auf dem CDO).
pub(super) fn show_native_ticker_now(engine: &Engine, text: &str) -> Result<()> {
    if text.is_empty() || is_fast_traveling_now(engine) {
        bail!("Ticker während Fast-Travel oder leer übersprungen");
    }
    let ui_cdo = cdo(engine, phoenix::ui_manager::FULL_NAME)?;
    let mut frame = engine.frame(&UI_ADD_TICKER)?;
    let msg = UeString::new(text);
    frame.set("NotificationText", msg.as_fstring())?;
    // SAFETY: game thread; `ui_cdo` ist der lebende UIManager-CDO; `msg` lebt bis nach invoke.
    unsafe { engine.invoke(ui_cdo, &mut frame) };
    Ok(())
}

/// Öffnet ein echtes Hogwarts-Legacy-OK-Popup-Fenster über `Phoenix.UIManager.ShowOkPopup`
/// (Original-Hintergrund, -Schriftart, -Ornamente und -Sound, ohne das Spiel zu pausieren).
pub(super) fn show_native_popup_now(
    engine: &Engine,
    title: &str,
    description: &str,
) -> Result<Option<NativePopupHandle>> {
    if is_fast_traveling_now(engine) {
        return Ok(None);
    }
    let Some(ui_manager) = engine
        .first_instance(phoenix::ui_manager::FULL_NAME)
        .filter(|ptr| engine.is_live(*ptr))
    else {
        return Ok(None);
    };
    if let Ok(mut ready) = engine.frame(&UI_IS_POPUP_READY) {
        // SAFETY: game thread; ui_manager geprüft live.
        unsafe { engine.invoke(ui_manager, &mut ready) };
        if !ready.get_bool("ReturnValue").unwrap_or(true) {
            return Ok(None);
        }
    }
    let mut frame = engine.frame(&UI_SHOW_OK_POPUP)?;
    let title_s = UeString::new(title);
    let desc_s = UeString::new(description);
    frame.set("TitleString", title_s.as_fstring())?;
    frame.set("DescriptionString", desc_s.as_fstring())?;
    let _ = frame.set_bool("IsDescTranslated", true);
    let _ = frame.set_bool("bPausesTheGame", false);
    let _ = frame.set::<usize>("ContentWidget", 0);
    let _ = frame.set::<u8>("PopupPriority", 0);
    let _ = frame.set_bool("bAutoCloseOnButtonPress", true);
    let _ = frame.set::<i32>("ZOrder", 10);
    // SAFETY: game thread; `ui_manager` lebt; `title_s` & `desc_s` leben bis nach invoke.
    unsafe { engine.invoke(ui_manager, &mut frame) };
    let popup_ptr: usize = frame.get("ReturnValue").unwrap_or(0);
    if popup_ptr == 0 || !engine.is_live(popup_ptr) {
        return Ok(None);
    }
    // SAFETY: `popup_ptr` wurde gerade von `ShowOkPopup` erzeugt und als live geprüft.
    let Some(header) = (unsafe { engine.header(popup_ptr) }) else {
        return Ok(None);
    };
    let handle = NativePopupHandle {
        ptr: popup_ptr,
        name: (
            header.name_private.comparison_index,
            header.name_private.number,
        ),
    };
    info!(
        title,
        popup = format_args!("0x{popup_ptr:x}"),
        "natives Hogwarts-Legacy-Popup über UIManager.ShowOkPopup geöffnet"
    );
    Ok(Some(handle))
}

/// Prüft auf der Game-Thread, ob das über `ShowOkPopup` geöffnete Fenster noch aktiv im Viewport ist.
pub(super) fn is_native_popup_open_now(engine: &Engine, handle: NativePopupHandle) -> bool {
    if !engine.is_live(handle.ptr) {
        return false;
    }
    // SAFETY: `handle.ptr` ist live; `header` prüft die Seite vor dem Lesen.
    let Some(header) = (unsafe { engine.header(handle.ptr) }) else {
        return false;
    };
    if (
        header.name_private.comparison_index,
        header.name_private.number,
    ) != handle.name
    {
        return false;
    }
    if crate::ue::memory::read_checked::<u8>(handle.ptr + POPUP_CLOSED_EVENT_SENT_OFFSET)
        .unwrap_or(1)
        != 0
    {
        return false;
    }
    if let Ok(mut frame) = engine.frame(&umg::user_widget::functions::IS_IN_VIEWPORT) {
        // SAFETY: game thread; `handle.ptr` ist als lebendes UPopupScreen verifiziert.
        unsafe { engine.invoke(handle.ptr, &mut frame) };
        return frame.get_bool("ReturnValue").unwrap_or(false);
    }
    true
}

/// Aktualisiert den Beschreibungstext eines offenen nativen `UPopupScreen` live (z. B. nach Kauf).
pub(super) fn update_native_popup_body_now(
    engine: &Engine,
    handle: NativePopupHandle,
    description: &str,
) -> Result<bool> {
    if !is_native_popup_open_now(engine, handle) {
        return Ok(false);
    }
    let mut frame = engine.frame(&POPUP_SET_DESCRIPTION)?;
    let desc_s = UeString::new(description);
    frame.set("DescriptionString", desc_s.as_fstring())?;
    let _ = frame.set_bool("isTranslated", true);
    // SAFETY: game thread; `handle.ptr` ist offen & verifiziert; `desc_s` lebt bis nach invoke.
    unsafe { engine.invoke(handle.ptr, &mut frame) };
    Ok(true)
}

/// Schließt ein offenes natives `UPopupScreen` sauber über `UPopupScreen::ClosePopup(0)`.
pub(super) fn close_native_popup_now(engine: &Engine, handle: NativePopupHandle) -> Result<()> {
    if !is_native_popup_open_now(engine, handle) {
        return Ok(());
    }
    let mut frame = engine.frame(&POPUP_CLOSE)?;
    let _ = frame.set::<i32>("CompletionActionIndex", 0);
    // SAFETY: game thread; `handle.ptr` ist offen & verifiziert.
    unsafe { engine.invoke(handle.ptr, &mut frame) };
    Ok(())
}

/// Liest alle aktuell belegten Zauber-Slots aus `QuickActionManager` über alle 3 Indizes
/// (`GroupIndex`, `MacroIndex`, `ActionIndex`), gefiltert auf `EUIQActionBarType::QuickAction_Spells` (0).
pub(super) fn read_spell_slots_now(engine: &Engine) -> Result<Vec<SpellSlot>> {
    use arcantia_sdk::ue::FName;
    use phoenix::quick_action_manager as bar;

    const QUICK_ACTION_SPELLS: u8 = 0;

    let bar_library = cdo(engine, bar::FULL_NAME)?;

    let group_count = engine
        .frame(&bar::functions::GET_ACTION_GROUP_COUNT)
        .ok()
        .and_then(|mut f| {
            // SAFETY: game thread; statische Methode auf CDO.
            unsafe { engine.invoke(bar_library, &mut f) };
            f.get::<i32>("ReturnValue").ok()
        })
        .unwrap_or(4)
        .clamp(1, 4) as u8;

    // Frames einmal vor der Schleife bauen (0 Allokationen/Mutex-Locks pro Slot) und nur
    // `ActionIndex = 0` abfragen (Zaubersets liegen laut Live-Log immer auf ActionIndex 0 ->
    // 16 statt 80-96 ProcessEvent-Aufrufe pro Poll, keine Mikroruckler!).
    let mut ty = engine.frame(&bar::functions::GET_ITEM_TYPE)?;
    let mut frame = engine.frame(&bar::functions::GET_ITEM_NAME)?;

    let mut slots = Vec::new();
    for group in 0u8..group_count {
        for slot in 0u8..4 {
            ty.reset();
            if ty.set::<i32>("GroupIndex", group.into()).is_err()
                || ty.set::<i32>("MacroIndex", slot.into()).is_err()
                || ty.set::<i32>("ItemIndex", 0).is_err()
            {
                continue;
            }
            // SAFETY: game thread; statische Methode auf CDO.
            unsafe { engine.invoke(bar_library, &mut ty) };
            let Ok(item_type) = ty.get::<u8>("ReturnValue") else {
                continue;
            };
            if item_type != QUICK_ACTION_SPELLS {
                continue;
            }

            frame.reset();
            if frame.set::<i32>("GroupIndex", group.into()).is_err()
                || frame.set::<i32>("MacroIndex", slot.into()).is_err()
                || frame.set::<i32>("ActionIndex", 0).is_err()
            {
                continue;
            }
            // SAFETY: game thread; statische Methode auf CDO.
            unsafe { engine.invoke(bar_library, &mut frame) };
            let Ok(fname) = frame.get::<FName>("ItemName") else {
                continue;
            };
            let Some(s) = engine.names.resolve_checked(fname) else {
                continue;
            };
            let trimmed = s.trim();
            let norm = trimmed
                .strip_prefix("Spell_")
                .unwrap_or(trimmed)
                .strip_suffix("SpellTool")
                .unwrap_or(trimmed.strip_prefix("Spell_").unwrap_or(trimmed));
            if norm.is_empty()
                || norm.eq_ignore_ascii_case("None")
                || !norm
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_')
            {
                continue;
            }
            slots.push(SpellSlot {
                group,
                slot,
                action: 0,
                spell: norm.to_owned(),
            });
        }
    }

    static LOGGED_ONCE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !LOGGED_ONCE.swap(true, std::sync::atomic::Ordering::Relaxed) {
        info!(group_count, slots = ?slots, "QuickActionManager erste Slot-Abfrage");
    }

    slots.sort();
    slots.dedup_by(|a, b| a.group == b.group && a.slot == b.slot && a.action == b.action);
    Ok(slots)
}

/// Ator em que o `SpellTool` está mirando (0 = nenhum).
pub(super) fn active_target_now(engine: &Engine, tool: ObjectPtr) -> Result<ObjectPtr> {
    if !engine.is_live(tool) {
        return Ok(0);
    }
    let mut frame = engine.frame(&phoenix::spell_tool::functions::GET_ACTIVE_TARGET)?;
    // SAFETY: game thread; `tool` é o ASpellTool vivo que acabou de ser ativado.
    unsafe { engine.invoke(tool, &mut frame) };
    frame.get("ReturnValue")
}

// ----- efeitos de feitiço -----

pub(super) const NIAGARA_FUNCTION_LIBRARY: &str = "Niagara.NiagaraFunctionLibrary";

pub(super) const SPAWN_SYSTEM_AT_LOCATION: arcantia_sdk::FunctionRef =
    arcantia_sdk::FunctionRef {
        full_name: "Function Niagara.NiagaraFunctionLibrary.SpawnSystemAtLocation",
        owner: "Niagara.NiagaraFunctionLibrary",
        name: "SpawnSystemAtLocation",
        signature: "struct UNiagaraComponent* SpawnSystemAtLocation(struct UObject* WorldContextObject, struct UNiagaraSystem* SystemTemplate, struct FVector Location, struct FRotator Rotation, struct FVector Scale, bool bAutoDestroy, bool bAutoActivate, enum class ENCPoolMethod PoolingMethod, bool bPreCullCheck)",
        flags: "Final|Native|Static|Public|HasDefaults|BlueprintCallable",
    };

pub(super) const SCENE_SET_WORLD_LOCATION: arcantia_sdk::FunctionRef =
    arcantia_sdk::FunctionRef {
        full_name: "Function Engine.SceneComponent.K2_SetWorldLocation",
        owner: "Engine.SceneComponent",
        name: "K2_SetWorldLocation",
        signature: "void K2_SetWorldLocation(struct FVector NewLocation, bool bSweep, struct FHitResult& SweepHitResult, bool bTeleport)",
        flags: "Final|Native|Public|HasOutParms|HasDefaults|BlueprintCallable",
    };

/// Spawnt ein `UNiagaraSystem*` direkt an einer 3D-Weltposition — ohne `UFXFilter` und ohne
/// Zauberstab-Bone-Abhängigkeit, mit explizitem `Scale = (scale, scale, scale)` und
/// `bPreCullCheck = false`, damit Mitspieler-Zauber immer sichtbar sind.
pub(super) fn spawn_niagara_at_now(
    engine: &Engine,
    world_ctx: ObjectPtr,
    system: ObjectPtr,
    location: Vec3,
    pitch: f32,
    yaw: f32,
    scale: f32,
) -> Result<ObjectPtr> {
    let lib = cdo(engine, NIAGARA_FUNCTION_LIBRARY)?;
    let mut frame = engine.frame(&SPAWN_SYSTEM_AT_LOCATION)?;
    frame.set("WorldContextObject", world_ctx)?;
    frame.set("SystemTemplate", system)?;
    frame.set("Location", fvector(location))?;
    frame.set(
        "Rotation",
        FRotator {
            pitch,
            yaw,
            roll: 0.0,
        },
    )?;
    frame.set(
        "Scale",
        FVector {
            x: scale,
            y: scale,
            z: scale,
        },
    )?;
    frame.set_bool("bAutoDestroy", true)?;
    frame.set_bool("bAutoActivate", true)?;
    let _ = frame.set::<u8>("PoolingMethod", 0);
    let _ = frame.set_bool("bPreCullCheck", false);
    // SAFETY: game thread; `world_ctx` und `system` wurden vorab als lebendig geprüft.
    unsafe { engine.invoke(lib, &mut frame) };
    Ok(frame.get::<ObjectPtr>("ReturnValue").unwrap_or(0))
}

/// Spawnt ein klassisches `UParticleSystem*` direkt an einer 3D-Weltposition (`SpawnEmitterAtLocation`).
pub(super) fn spawn_emitter_at_now(
    engine: &Engine,
    world_ctx: ObjectPtr,
    emitter: ObjectPtr,
    location: Vec3,
    pitch: f32,
    yaw: f32,
    scale: f32,
) -> Result<ObjectPtr> {
    use engine::gameplay_statics::{FULL_NAME, functions};

    let gs = cdo(engine, FULL_NAME)?;
    let mut frame = engine.frame(&functions::SPAWN_EMITTER_AT_LOCATION)?;
    frame.set("WorldContextObject", world_ctx)?;
    frame.set("EmitterTemplate", emitter)?;
    frame.set("Location", fvector(location))?;
    frame.set(
        "Rotation",
        FRotator {
            pitch,
            yaw,
            roll: 0.0,
        },
    )?;
    frame.set(
        "Scale",
        FVector {
            x: scale,
            y: scale,
            z: scale,
        },
    )?;
    frame.set_bool("bAutoDestroy", true)?;
    let _ = frame.set::<u8>("PoolingMethod", 0);
    let _ = frame.set_bool("bAutoActivateSystem", true);
    // SAFETY: game thread; `world_ctx` und `emitter` wurden vorab als lebendig geprüft.
    unsafe { engine.invoke(gs, &mut frame) };
    Ok(frame.get::<ObjectPtr>("ReturnValue").unwrap_or(0))
}

/// Bewegt eine lebende `USceneComponent` (z. B. fliegendes `UNiagaraComponent`-Projektil) an eine neue Weltposition.
pub(super) fn move_component_world_now(
    engine: &Engine,
    component: ObjectPtr,
    location: Vec3,
) -> Result<()> {
    if component == 0 || !engine.is_live(component) {
        return Ok(());
    }
    let mut frame = engine.frame(&SCENE_SET_WORLD_LOCATION)?;
    frame.set("NewLocation", fvector(location))?;
    frame.set_bool("bSweep", false)?;
    frame.set_bool("bTeleport", true)?;
    // SAFETY: game thread; `component` lebt und ist eine USceneComponent (UNiagaraComponent/UParticleSystemComponent).
    unsafe { engine.invoke(component, &mut frame) };
    Ok(())
}

/// Beendet eine laufende Partikel-/Niagara-Komponente sauber (`UActorComponent::Deactivate`).
pub(super) fn deactivate_component_now(engine: &Engine, component: ObjectPtr) -> Result<()> {
    if component == 0 || !engine.is_live(component) {
        return Ok(());
    }
    let mut frame = engine.frame(&engine::actor_component::functions::DEACTIVATE)?;
    // SAFETY: game thread; `component` lebt.
    unsafe { engine.invoke(component, &mut frame) };
    Ok(())
}

/// `MultiFX2Manager.SpawnFX` com o efeito `fx` (um `UMultiFX2_Base*` do CDO do feitiço,
/// vorrangig für Audio `UMultiFX2_Sfx`). Gibt das erzeugte `FMultiFX2Handle` zurück.
pub(super) fn spawn_fx_now(
    engine: &Engine,
    fx: ObjectPtr,
    target: ObjectPtr,
    instigator: ObjectPtr,
    location: Vec3,
    pitch: f32,
    yaw: f32,
) -> Result<u64> {
    use multifx2::multi_fx2_manager::{FULL_NAME, functions};

    let manager = cdo(engine, FULL_NAME)?;
    let mut frame = engine.frame(&functions::SPAWN_FX)?;
    // `FMultiFX2Var` tem só o ponteiro `FX` (0x08 bytes no dump).
    frame.set("Var", fx)?;
    frame.set("Target", target)?;
    frame.set("Instigator", instigator)?;
    frame.set("Location", fvector(location))?;
    frame.set(
        "Rotation",
        FRotator {
            pitch,
            yaw,
            roll: 0.0,
        },
    )?;
    // AttachPointName fica NAME_None.
    // SAFETY: game thread; `fx`, `target` e `instigator` conferidos vivos pelo chamador.
    unsafe { engine.invoke(manager, &mut frame) };
    Ok(frame.get::<u64>("ReturnValue").unwrap_or(0))
}

// ----- hora, clima e save (#27) -----

/// Hora do jogo (0–24) por `Scheduler.GetSimulatedHourBP/MinuteBP`.
pub(super) fn game_hour_now(engine: &Engine) -> Result<f32> {
    use gamescheduler::scheduler::{FULL_NAME, functions};

    let scheduler = cdo(engine, FULL_NAME)?;
    let mut hour = engine.frame(&functions::GET_SIMULATED_HOUR_BP)?;
    // SAFETY: game thread; função estática chamada no CDO.
    unsafe { engine.invoke(scheduler, &mut hour) };
    let mut minute = engine.frame(&functions::GET_SIMULATED_MINUTE_BP)?;
    // SAFETY: idem.
    unsafe { engine.invoke(scheduler, &mut minute) };
    let (h, m): (i32, i32) = (hour.get("ReturnValue")?, minute.get("ReturnValue")?);
    if !(0..24).contains(&h) || !(0..60).contains(&m) {
        bail!("hora do jogo implausível: {h}:{m}");
    }
    Ok(h as f32 + m as f32 / 60.0)
}

/// Instância do `Scheduler` (`Scheduler.Get()`).
fn scheduler_instance(engine: &Engine) -> Result<ObjectPtr> {
    use gamescheduler::scheduler::{FULL_NAME, functions};

    let scheduler = cdo(engine, FULL_NAME)?;
    let mut get = engine.frame(&functions::GET)?;
    // SAFETY: game thread; função estática chamada no CDO.
    unsafe { engine.invoke(scheduler, &mut get) };
    let instance: ObjectPtr = get.get("ReturnValue")?;
    if instance == 0 || !engine.is_live(instance) {
        bail!("Scheduler.Get() sem instância");
    }
    Ok(instance)
}

/// Avança o relógio do jogo até `hours:minutes` (`Scheduler.AdvanceTimeTo`) e, se
/// `frozen` vier, para/solta o relógio (`Scheduler.StopTime` com o cadeado "ARCANTIA").
pub(super) fn set_time_now(
    engine: &Engine,
    hours: i32,
    minutes: i32,
    frozen: Option<bool>,
) -> Result<()> {
    use gamescheduler::scheduler::functions;

    let instance = scheduler_instance(engine)?;
    let mut advance = engine.frame(&functions::ADVANCE_TIME_TO)?;
    advance.set::<i32>("InDays", 0)?;
    advance.set::<i32>("InHours", hours)?;
    advance.set::<i32>("InMinutes", minutes)?;
    advance.set::<i32>("InSeconds", 0)?;
    // SAFETY: game thread; instância viva (conferida em `scheduler_instance`).
    unsafe { engine.invoke(instance, &mut advance) };
    if let Some(stop) = frozen {
        // SAFETY: game thread (contrato do módulo).
        let lock = unsafe { engine.make_name(TIME_LOCK_NAME) }?;
        let mut frame = engine.frame(&functions::STOP_TIME)?;
        frame.set_bool("InStop", stop)?;
        frame.set("InLockName", lock)?;
        // SAFETY: game thread; instância viva.
        unsafe { engine.invoke(instance, &mut frame) };
    }
    info!(hours, minutes, ?frozen, "hora do servidor aplicada");
    Ok(())
}

/// Presets de clima válidos no mapa atual (`WeatherMasterComponent.GetValidWeatherPresets`).
///
/// O `TArray` de saída é alocado pelo jogo e não é devolvido ao alocador dele (vazamento
/// pequeno); por isso a ponte guarda o resultado por mapa.
pub(super) fn weather_presets_now(
    engine: &Engine,
    world_context: ObjectPtr,
) -> Result<Vec<String>> {
    use weather::weather_master_component::{FULL_NAME, functions};

    let component = cdo(engine, FULL_NAME)?;
    let mut frame = engine.frame(&functions::GET_VALID_WEATHER_PRESETS)?;
    frame.set("WorldContextObject", world_context)?;
    // SAFETY: game thread; função estática; contexto vivo (conferido pelo chamador).
    unsafe { engine.invoke(component, &mut frame) };
    let array: RawArray = frame.get("WeatherPresets")?;
    if array.data == 0 || array.num <= 0 {
        return Ok(Vec::new());
    }
    let count = array.num.min(MAX_WEATHER_PRESETS) as usize;
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let Some(name) = read_checked::<FName>(array.data + i * core::mem::size_of::<FName>())
        else {
            break;
        };
        // SAFETY: FName lido do array que o jogo acabou de preencher.
        if let Some(text) = unsafe { engine.names.resolve(name) } {
            out.push(text);
        }
    }
    Ok(out)
}

/// Força o clima (`WeatherMasterComponent.SetOverrideWeather`, transição gradual).
pub(super) fn set_weather_now(
    engine: &Engine,
    world_context: ObjectPtr,
    preset: &str,
) -> Result<()> {
    use weather::weather_master_component::{FULL_NAME, functions};

    let component = cdo(engine, FULL_NAME)?;
    // SAFETY: game thread (contrato do módulo).
    let name = unsafe { engine.make_name(preset) }?;
    let mut frame = engine.frame(&functions::SET_OVERRIDE_WEATHER)?;
    frame.set("WorldContextObject", world_context)?;
    frame.set("NewOverrideWeather", name)?;
    frame.set_bool("bInstantChange", false)?;
    // SAFETY: game thread; função estática; contexto vivo.
    unsafe { engine.invoke(component, &mut frame) };
    info!(preset, "clima do servidor aplicado");
    Ok(())
}

/// Garante o bloqueio do save local (`SaveManager.AddBlockRequest`) e devolve
/// `IsSaveGameBlocked()`.
pub(super) fn block_saves_now(engine: &Engine) -> Result<bool> {
    use phoenix::save_manager::{FULL_NAME, functions};

    let manager = cdo(engine, FULL_NAME)?;
    let is_blocked = |engine: &Engine| -> Result<bool> {
        let mut frame = engine.frame(&functions::IS_SAVE_GAME_BLOCKED)?;
        // SAFETY: game thread; função estática chamada no CDO.
        unsafe { engine.invoke(manager, &mut frame) };
        frame.get_bool("ReturnValue")
    };
    if is_blocked(engine)? {
        return Ok(true);
    }
    let mut add = engine.frame(&functions::ADD_BLOCK_REQUEST)?;
    add.set::<u8>("Reason", ESaveBlockReason::BLOCK_SAVE_UNKNOWN.0)?;
    // SAFETY: game thread; função estática chamada no CDO.
    unsafe { engine.invoke(manager, &mut add) };
    is_blocked(engine)
}

/// Ermittelt den existierenden rechten Hand-Socket am Skelett-Mesh eines Remote-Puppets.
fn find_wand_socket_now(engine: &Engine, mesh: ObjectPtr) -> Option<(FName, String)> {
    let mut candidates: Vec<String> = Vec::with_capacity(8);
    if let Ok(g) = LOCAL_WAND_SOCKET.lock()
        && let Some(ref s) = *g
    {
        candidates.push(s.clone());
    }
    for &fallback in &[
        "WandSocket",
        "SKT_RightHand",
        "RightHandSocket",
        "RightHand",
        "RightHand_Socket",
        "SKT_RightHandWeapon",
        "hand_r",
    ] {
        if !candidates.iter().any(|c| c.eq_ignore_ascii_case(fallback)) {
            candidates.push(fallback.to_owned());
        }
    }
    let mut check = engine.frame(&SCENE_DOES_SOCKET_EXIST).ok()?;
    for name in candidates {
        // SAFETY: game thread (contrato do módulo).
        let Ok(fname) = (unsafe { engine.make_name(&name) }) else {
            continue;
        };
        check.reset();
        if check.set("InSocketName", fname).is_err() {
            continue;
        }
        // SAFETY: game thread; mesh ist ein lebendes USkeletalMeshComponent.
        unsafe { engine.invoke(mesh, &mut check) };
        if check.get_bool("ReturnValue").unwrap_or(false) {
            return Some((fname, name));
        }
    }
    None
}

/// Fallback-Zauberstab-Stil, falls der Remote-Spieler noch keinen eigenen `Arc_Wand` geschickt hat.
pub(super) fn default_wand_style() -> String {
    if let Ok(g) = LOCAL_WAND_STYLE.lock()
        && let Some(ref s) = *g
    {
        return s.clone();
    }
    "WandStyle_Default".to_owned()
}

/// Setzt den visuellen Stil (`BP_CustomizableWand_C::SetWandStyle`) auf einem Remote-Zauberstab.
pub(super) fn set_wand_style_now(
    engine: &Engine,
    wand_actor: ObjectPtr,
    style: &str,
) -> Result<bool> {
    if !engine.is_live(wand_actor) || is_empty_appearance(style) {
        return Ok(false);
    }
    // SAFETY: game thread (contrato do módulo).
    let style_fname = unsafe { engine.make_name(style) }?;
    if let Ok(mut f) = engine.frame(&CUSTOM_WAND_SET_STYLE)
        && f.set("NewWandName", style_fname).is_ok()
    {
        // SAFETY: game thread; wand_actor ist ein lebender ABP_CustomizableWand_C.
        unsafe { engine.invoke(wand_actor, &mut f) };
        return Ok(true);
    }
    Ok(false)
}

/// Spawnt einen rein visuellen Zauberstab (`BP_CustomizableWand_C`) und hängt ihn an die rechte
/// Hand (`WandSocket`) des Remote-Puppets. Gibt `Ok(None)` zurück, solange der Charakter noch lädt.
pub(super) fn spawn_wand_prop_now(
    engine: &Engine,
    world_context: ObjectPtr,
    puppet_actor: ObjectPtr,
    class: ObjectPtr,
    style: &str,
) -> Result<Option<ObjectPtr>> {
    if !engine.is_live(puppet_actor) || is_character_loading_now(engine, puppet_actor) {
        return Ok(None);
    }
    let Some(mesh) = find_mesh_with_skeleton_now(engine, puppet_actor) else {
        return Ok(None);
    };
    let Some((socket_fname, socket_name)) = find_wand_socket_now(engine, mesh) else {
        debug!("kein passender Zauberstab-Socket auf Remote-Puppet-Mesh gefunden");
        return Ok(None);
    };

    let pos = actor_location_now(engine, puppet_actor).unwrap_or(Vec3::ZERO);
    let wand = spawn_now(engine, world_context, class, pos, 0.0, 1.0, false)?;

    // Direkt an die rechte Hand des Puppets hängen (`EAttachmentRule::SnapToTarget = 2`,
    // `ScaleRule = KeepRelative = 0`).
    let mut attach = engine.frame(&engine::actor::functions::K2_ATTACH_TO_COMPONENT)?;
    attach.set("Parent", mesh)?;
    attach.set("SocketName", socket_fname)?;
    attach.set::<u8>("LocationRule", 2)?;
    attach.set::<u8>("RotationRule", 2)?;
    attach.set::<u8>("ScaleRule", 0)?;
    attach.set_bool("bWeldSimulatedBodies", false)?;
    // SAFETY: game thread; wand und mesh leben beide.
    unsafe { engine.invoke(wand, &mut attach) };

    let effective_style = if is_empty_appearance(style) {
        default_wand_style()
    } else {
        style.to_owned()
    };
    let style_ok = set_wand_style_now(engine, wand, &effective_style).unwrap_or(false);
    let _ = set_actor_hidden_now(engine, wand, is_cinematic_hidden());
    info!(
        socket = %socket_name,
        style = %effective_style,
        style_ok,
        "visueller Remote-Zauberstab gespawnt und angehängt"
    );
    Ok(Some(wand))
}

/// Stellt nach einem Outfit-/Look-Rebuild sicher, dass der Remote-Zauberstab noch am Hand-Socket hängt.
pub(super) fn ensure_wand_attached_now(
    engine: &Engine,
    puppet_actor: ObjectPtr,
    wand_actor: ObjectPtr,
) -> Result<bool> {
    if !engine.is_live(puppet_actor) || !engine.is_live(wand_actor) {
        return Ok(false);
    }
    let Some(mesh) = find_mesh_with_skeleton_now(engine, puppet_actor) else {
        return Ok(false);
    };
    if let Some(root) = pointer(wand_actor, engine::actor::offsets::ROOT_COMPONENT)
        .filter(|p| engine.is_live(*p))
        && let Ok(mut pf) = engine.frame(&engine::scene_component::functions::GET_ATTACH_PARENT)
    {
        // SAFETY: game thread; root lebt.
        unsafe { engine.invoke(root, &mut pf) };
        if pf.get::<ObjectPtr>("ReturnValue").ok() == Some(mesh) {
            return Ok(true);
        }
    }
    let Some((socket_fname, _)) = find_wand_socket_now(engine, mesh) else {
        return Ok(false);
    };
    let mut attach = engine.frame(&engine::actor::functions::K2_ATTACH_TO_COMPONENT)?;
    attach.set("Parent", mesh)?;
    attach.set("SocketName", socket_fname)?;
    attach.set::<u8>("LocationRule", 2)?;
    attach.set::<u8>("RotationRule", 2)?;
    attach.set::<u8>("ScaleRule", 0)?;
    attach.set_bool("bWeldSimulatedBodies", false)?;
    // SAFETY: game thread; wand_actor und mesh leben.
    unsafe { engine.invoke(wand_actor, &mut attach) };
    Ok(true)
}

/// Blendet einen Actor (Puppet, Reittier, Besen oder Remote-Zauberstab) ein oder aus.
///
/// Bei `Character`-Puppets (und Besen) wird zusätzlich `ManagedStateComponent` mit
/// `HIGHEST_VISIBILITY_PRIORITY` (`15`) gesetzt bzw. beim Wieder-Einblenden beendet/`show_now`
/// gerufen, damit ein vorheriges `show_now(Priority = 15)` das Ausblenden in Cutscenes niemals blockiert.
pub(super) fn set_actor_hidden_now(
    engine: &Engine,
    actor: ObjectPtr,
    hidden: bool,
) -> Result<()> {
    use arcantia_sdk::utilitiesruntime::managed_state_component as managed;

    if !engine.is_live(actor) {
        return Ok(());
    }
    let uses_managed_visibility = engine
        .find_class(engine::character::FULL_NAME)
        // SAFETY: `actor` ist geprüft live; `cls` stammt aus GObjects.
        .is_some_and(|cls| unsafe { engine.is_a(actor, cls) })
        || is_flying_broom(engine, actor);
    if uses_managed_visibility
        && let Ok(mgr) = cdo(engine, managed::FULL_NAME)
    {
        if let Ok(mut finish) =
            engine.frame(&managed::functions::BP_FINISH_SETTING_HIDDEN_PRIORITIZED)
            && finish.set("Actor", actor).is_ok()
            && finish
                .set::<u8>("Priority", HIGHEST_VISIBILITY_PRIORITY)
                .is_ok()
            && finish.set("Provider", actor).is_ok()
        {
            // SAFETY: game thread; statische Funktion auf CDO; actor lebt.
            unsafe { engine.invoke(mgr, &mut finish) };
        }
        if hidden {
            if let Ok(mut hide_f) =
                engine.frame(&managed::functions::BP_START_SETTING_HIDDEN_PRIORITIZED)
                && hide_f.set("Actor", actor).is_ok()
                && hide_f.set_bool("IsHidden", true).is_ok()
                && hide_f
                    .set::<u8>("Priority", HIGHEST_VISIBILITY_PRIORITY)
                    .is_ok()
                && hide_f.set("Provider", actor).is_ok()
            {
                // SAFETY: game thread; statische Funktion auf CDO; actor lebt.
                unsafe { engine.invoke(mgr, &mut hide_f) };
            }
        } else {
            let _ = show_now(engine, actor);
        }
    }
    let mut f = engine.frame(&engine::actor::functions::SET_ACTOR_HIDDEN_IN_GAME)?;
    f.set_bool("bNewHidden", hidden)?;
    // SAFETY: game thread; actor lebt.
    unsafe { engine.invoke(actor, &mut f) };
    Ok(())
}

/// Weltposition der Zauberstabspitze (`WandSocketTip` oder Actor-Position) eines Remote-Zauberstabs,
/// damit Fremdzauber-VFX direkt aus der Stabspitze starten.
pub(super) fn wand_tip_location_now(engine: &Engine, wand_actor: ObjectPtr) -> Option<Vec3> {
    if !engine.is_live(wand_actor) {
        return None;
    }
    // `ABP_CustomizableWand_C::Wand Mesh Component` liegt laut BP_CustomizableWand_classes.h bei +0x250.
    // Zusätzlich mit `is_a(scene_comp_cls)` absichern, falls der Fallback `BP_PlayerWand_SR_C` aktiv ist!
    if let Some(scene_comp_cls) = engine.find_class(engine::scene_component::FULL_NAME)
        && let Some(wand_mesh) = pointer(wand_actor, 0x250).filter(|p| {
            engine.is_live(*p)
                // SAFETY: `*p` ist geprüft live; `scene_comp_cls` stammt aus GObjects.
                && unsafe { engine.is_a(*p, scene_comp_cls) }
        })
        // SAFETY: game thread (contrato do módulo).
        && let Ok(tip_fname) = (unsafe { engine.make_name("WandSocketTip") })
        && let Ok(mut check) = engine.frame(&SCENE_DOES_SOCKET_EXIST)
        && check.set("InSocketName", tip_fname).is_ok()
    {
        // SAFETY: game thread; wand_mesh lebt.
        unsafe { engine.invoke(wand_mesh, &mut check) };
        if check.get_bool("ReturnValue").unwrap_or(false)
            && let Ok(mut loc_f) =
                engine.frame(&engine::scene_component::functions::GET_SOCKET_LOCATION)
            && loc_f.set("InSocketName", tip_fname).is_ok()
        {
            // SAFETY: game thread; wand_mesh lebt.
            unsafe { engine.invoke(wand_mesh, &mut loc_f) };
            if let Ok(v) = loc_f.get::<FVector>("ReturnValue")
                && (v.x != 0.0 || v.y != 0.0 || v.z != 0.0)
            {
                return Some(Vec3::new(v.x, v.y, v.z));
            }
        }
    }
    actor_location_now(engine, wand_actor)
}

fn actor_location_now(engine: &Engine, actor: ObjectPtr) -> Option<Vec3> {
    if !engine.is_live(actor) {
        return None;
    }
    let mut f = engine.frame(&engine::actor::functions::K2_GET_ACTOR_LOCATION).ok()?;
    // SAFETY: game thread; actor lebt.
    unsafe { engine.invoke(actor, &mut f) };
    let v = f.get::<FVector>("ReturnValue").ok()?;
    Some(Vec3::new(v.x, v.y, v.z))
}

// ---------------------------------------------------------------------------
// v11: Vanilla-Story-Koop Stufe 2 (Story-Gegner-Erkennung, Vitals & Echt-Schaden)
// ---------------------------------------------------------------------------

const ENEMY_CHARACTER_CLASS: &str = "Phoenix.Enemy_Character";
const BIPED_CHARACTER_CLASS: &str = "Phoenix.Biped_Character";

const ENEMY_IS_COMPANION: arcantia_sdk::FunctionRef = arcantia_sdk::FunctionRef {
    full_name: "Function Phoenix.Enemy_Character.IsCompanion",
    owner: ENEMY_CHARACTER_CLASS,
    name: "IsCompanion",
    signature: "bool IsCompanion()",
    flags: "Final|Native|Public|BlueprintCallable|BlueprintPure|Const",
};

const ENEMY_IS_COMBAT_OPPONENT: arcantia_sdk::FunctionRef = arcantia_sdk::FunctionRef {
    full_name: "Function Phoenix.Enemy_Character.IsCombatOpponent",
    owner: ENEMY_CHARACTER_CLASS,
    name: "IsCombatOpponent",
    signature: "bool IsCombatOpponent()",
    flags: "Final|Native|Public|BlueprintCallable|BlueprintPure|Const",
};

const ENEMY_IS_DUEL_OPPONENT: arcantia_sdk::FunctionRef = arcantia_sdk::FunctionRef {
    full_name: "Function Phoenix.Enemy_Character.IsDuelOpponent",
    owner: ENEMY_CHARACTER_CLASS,
    name: "IsDuelOpponent",
    signature: "bool IsDuelOpponent()",
    flags: "Final|Native|Public|BlueprintCallable|BlueprintPure|Const",
};

const ENEMY_IS_AGGRESSOR: arcantia_sdk::FunctionRef = arcantia_sdk::FunctionRef {
    full_name: "Function Phoenix.Enemy_Character.IsAggressor",
    owner: ENEMY_CHARACTER_CLASS,
    name: "IsAggressor",
    signature: "bool IsAggressor()",
    flags: "Final|Native|Public|BlueprintCallable|BlueprintPure|Const",
};

const OBJ_STATE_GET_HEALTH: arcantia_sdk::FunctionRef = arcantia_sdk::FunctionRef {
    full_name: "Function Phoenix.ObjectStateInfo.GetHealth",
    owner: "Phoenix.ObjectStateInfo",
    name: "GetHealth",
    signature: "float GetHealth()",
    flags: "Final|Native|Public|BlueprintCallable|BlueprintPure|Const",
};

const OBJ_STATE_IS_DEAD: arcantia_sdk::FunctionRef = arcantia_sdk::FunctionRef {
    full_name: "Function Phoenix.ObjectStateInfo.IsDead",
    owner: "Phoenix.ObjectStateInfo",
    name: "IsDead",
    signature: "bool IsDead()",
    flags: "Final|Native|Public|BlueprintCallable|BlueprintPure|Const",
};

const OBJ_STATE_ADJUST_HEALTH: arcantia_sdk::FunctionRef = arcantia_sdk::FunctionRef {
    full_name: "Function Phoenix.ObjectStateInfo.AdjustHealth",
    owner: "Phoenix.ObjectStateInfo",
    name: "AdjustHealth",
    signature: "bool AdjustHealth(float change, bool bIndicateHUD)",
    flags: "Native|Public|BlueprintCallable",
};

const BIPED_ADJUST_HEALTH: arcantia_sdk::FunctionRef = arcantia_sdk::FunctionRef {
    full_name: "Function Phoenix.Biped_Character.AdjustHealth",
    owner: BIPED_CHARACTER_CLASS,
    name: "AdjustHealth",
    signature: "bool AdjustHealth(float change, bool bDontKill)",
    flags: "Final|Native|Public|BlueprintCallable",
};

#[derive(Debug, Clone)]
pub(super) struct HostCombatInfo {
    pub hostile: bool,
    pub dead: bool,
    pub vitals: arcantia_protocol::Vitals,
    pub display_name: String,
}

fn invoke_bool_0(engine: &Engine, target: ObjectPtr, func: &arcantia_sdk::FunctionRef) -> bool {
    let Ok(mut f) = engine.frame(func) else {
        return false;
    };
    // SAFETY: Game-Thread, `target` vom Aufrufer auf `is_live` + passende Klasse geprüft.
    unsafe { engine.invoke(target, &mut f) };
    f.get_bool("ReturnValue").unwrap_or(false)
}

fn read_state_vitals_now(
    engine: &Engine,
    state_info: ObjectPtr,
) -> Option<(bool, arcantia_protocol::Vitals)> {
    if state_info == 0 || !engine.is_live(state_info) {
        return None;
    }
    let dead = invoke_bool_0(engine, state_info, &OBJ_STATE_IS_DEAD);
    let mut f_max = engine
        .frame(&phoenix::object_state_info::functions::GET_MAX_HEALTH)
        .ok()?;
    let mut f_cur = engine.frame(&OBJ_STATE_GET_HEALTH).ok()?;
    // SAFETY: Game-Thread, `state_info` geprüft live.
    unsafe {
        engine.invoke(state_info, &mut f_max);
        engine.invoke(state_info, &mut f_cur);
    }
    let max_hp: f32 = f_max.get("ReturnValue").ok()?;
    let cur_hp: f32 = f_cur.get("ReturnValue").ok()?;
    if !max_hp.is_finite() || max_hp <= 0.0 || !cur_hp.is_finite() {
        return None;
    }
    let clean_max = max_hp.clamp(1.0, 5_000_000.0);
    let clean_cur = if dead || cur_hp <= 0.0 {
        0.0
    } else {
        cur_hp.clamp(0.0, clean_max)
    };
    Some((
        dead || clean_cur <= 0.0,
        arcantia_protocol::Vitals {
            health: clean_cur,
            max_health: clean_max,
        },
    ))
}

fn is_hostile_enemy_archetype(class_short: &str) -> bool {
    let lower = class_short.to_ascii_lowercase();
    [
        "goblin",
        "loyalist",
        "poacher",
        "ashwinder",
        "darkwizard",
        "dugbog",
        "spider",
        "acromantula",
        "troll",
        "inferi",
        "wolf",
        "mongrel",
        "animagus",
        "pensieve",
        "sentinel",
        "protector",
        "guardian",
        "mannequin",
        "dummy",
        "harlow",
        "rookwood",
        "ranrok",
        "enemy",
    ]
    .iter()
    .any(|pat| lower.contains(pat))
}

fn friendly_enemy_label(class_short: &str) -> String {
    let lower = class_short.to_ascii_lowercase();
    if lower.contains("troll") {
        "Troll :: en: Troll".into()
    } else if lower.contains("goblin") || lower.contains("loyalist") || lower.contains("ranrok") {
        "Kobold :: en: Goblin".into()
    } else if lower.contains("spider") || lower.contains("acromantula") {
        "Spinne :: en: Spider".into()
    } else if lower.contains("dugbog") {
        "Sumpfkratzer :: en: Dugbog".into()
    } else if lower.contains("inferi") {
        "Inferius :: en: Inferius".into()
    } else if lower.contains("wolf") || lower.contains("mongrel") {
        "Straßenköter :: en: Dark Mongrel".into()
    } else if lower.contains("pensieve") || lower.contains("sentinel") || lower.contains("guardian")
    {
        "Denkarium-Wächter :: en: Pensieve Guardian".into()
    } else if lower.contains("poacher")
        || lower.contains("ashwinder")
        || lower.contains("darkwizard")
        || lower.contains("animagus")
    {
        "Schwarzer Magier :: en: Dark Wizard".into()
    } else if lower.contains("dummy") || lower.contains("mannequin") {
        "Übungspuppe :: en: Training Dummy".into()
    } else {
        "Gegner :: en: Opponent".into()
    }
}

/// Prüft auf der Game-Thread, ob ein gescannter `ACharacter` ein angreifbarer Story-/Welt-Gegner
/// (`Phoenix.Enemy_Character`, kein Begleiter außer im Duell-Club) ist, und liest seine `Vitals`.
pub(super) fn inspect_host_npc_combat_now(
    engine: &Engine,
    actor: ObjectPtr,
    class_short: &str,
) -> Option<HostCombatInfo> {
    if !engine.is_live(actor) {
        return None;
    }
    let enemy_class = engine.find_class(ENEMY_CHARACTER_CLASS)?;
    // SAFETY: `actor` geprüft live, `enemy_class` aus GObjects.
    if !unsafe { engine.is_a(actor, enemy_class) } {
        return None;
    }
    let is_companion = invoke_bool_0(engine, actor, &ENEMY_IS_COMPANION);
    let is_duel = invoke_bool_0(engine, actor, &ENEMY_IS_DUEL_OPPONENT);
    // Story-Begleiter (Sebastian, Natsai, Poppy ...) sind außer in „Gekreuzte Stäbe"-Duellen
    // niemals feindliche Ziele für Mitspieler!
    if is_companion && !is_duel {
        return None;
    }
    let info = state_info_now(engine, actor).ok().unwrap_or(0);
    let (dead, vitals) = read_state_vitals_now(engine, info)?;
    let in_combat = is_duel
        || invoke_bool_0(engine, actor, &ENEMY_IS_COMBAT_OPPONENT)
        || invoke_bool_0(engine, actor, &ENEMY_IS_AGGRESSOR)
        || is_hostile_enemy_archetype(class_short);
    if !in_combat {
        return None;
    }
    let display_name = if is_duel {
        "Duellant :: en: Duelist".into()
    } else {
        friendly_enemy_label(class_short)
    };
    Some(HostCombatInfo {
        hostile: true,
        dead,
        vitals,
        display_name,
    })
}

/// Liest auf der Game-Thread für alle aktiv getrackten Story-Gegner die aktuellen `Vitals`.
pub(super) fn read_host_npc_vitals_batch_now(
    engine: &Engine,
    batch: &[(arcantia_protocol::EntityId, ObjectPtr, (u32, u32))],
) -> Vec<arcantia_protocol::HostNpcVitals> {
    let mut out = Vec::with_capacity(batch.len());
    for &(entity, actor, expected_name) in batch {
        if !engine.is_live(actor) || object_name(actor) != Some(expected_name) {
            out.push(arcantia_protocol::HostNpcVitals {
                entity,
                vitals: arcantia_protocol::Vitals {
                    health: 0.0,
                    max_health: 100.0,
                },
            });
            continue;
        }
        let info = state_info_now(engine, actor).ok().unwrap_or(0);
        if let Some((_, vitals)) = read_state_vitals_now(engine, info) {
            out.push(arcantia_protocol::HostNpcVitals { entity, vitals });
        }
    }
    out
}

/// Wendet auf dem Gruppenleiter-PC den Zauberschaden eines Mitspielers echt auf den lebenden
/// UE4-Story-Gegner an (`Biped_Character::AdjustHealth` / `ObjectStateInfo::AdjustHealth` +
/// `ANPC_Character::Kill` bei `<= 0` HP), damit `EncounterTracker` den Kampf-Fortschritt zählt.
pub(super) fn apply_host_npc_damage_now(
    engine: &Engine,
    actor: ObjectPtr,
    expected_name: (u32, u32),
    amount: f32,
) -> Result<Option<arcantia_protocol::Vitals>> {
    if in_fast_travel_window() || !amount.is_finite() || amount <= 0.0 {
        return Ok(None);
    }
    if !engine.is_live(actor) || object_name(actor) != Some(expected_name) {
        return Ok(None);
    }
    let Some(enemy_class) = engine.find_class(ENEMY_CHARACTER_CLASS) else {
        return Ok(None);
    };
    // SAFETY: `actor` geprüft live mit identischem FName.
    if !unsafe { engine.is_a(actor, enemy_class) } {
        return Ok(None);
    }
    let is_companion = invoke_bool_0(engine, actor, &ENEMY_IS_COMPANION);
    let is_duel = invoke_bool_0(engine, actor, &ENEMY_IS_DUEL_OPPONENT);
    if is_companion && !is_duel {
        return Ok(None);
    }

    let info = state_info_now(engine, actor)?;
    let Some((already_dead, before)) = read_state_vitals_now(engine, info) else {
        return Ok(None);
    };
    if already_dead {
        return Ok(Some(before));
    }

    let delta = -amount.abs();
    let is_biped = engine
        .find_class(BIPED_CHARACTER_CLASS)
        // SAFETY: `actor` geprüft live.
        .is_some_and(|cls| unsafe { engine.is_a(actor, cls) });

    if is_biped
        && let Ok(mut adj) = engine.frame(&BIPED_ADJUST_HEALTH)
        && adj.set("change", delta).is_ok()
        && adj.set_bool("bDontKill", is_duel && is_companion).is_ok()
    {
        // SAFETY: Game-Thread, `actor` ist lebender `ABiped_Character`.
        unsafe { engine.invoke(actor, &mut adj) };
    } else if let Ok(mut adj) = engine.frame(&OBJ_STATE_ADJUST_HEALTH)
        && adj.set("change", delta).is_ok()
        && adj.set_bool("bIndicateHUD", true).is_ok()
    {
        // SAFETY: Game-Thread, `info` ist lebendes `UObjectStateInfo`.
        unsafe { engine.invoke(info, &mut adj) };
    }

    let (mut after_dead, mut after_vitals) =
        read_state_vitals_now(engine, info).unwrap_or((false, before));

    // Falls der Treffer tödlich war (`before.health <= amount`) und der Gegner nicht in einem
    // nicht-tödlichen Begleiter-Duell steckt, `ANPC_Character::Kill()` nachziehen, falls `IsDead`
    // noch nicht umgesprungen ist — so erkennt `EncounterTracker` den Wellen-Kill garantiert.
    if !(is_duel && is_companion)
        && (after_vitals.health <= 0.05 || (before.health <= amount && after_vitals.health < 1.0))
        && !after_dead
    {
        let _ = kill_now(engine, actor, false);
        after_dead = true;
        after_vitals.health = 0.0;
    }

    debug!(
        before_hp = before.health,
        after_hp = after_vitals.health,
        max_hp = after_vitals.max_health,
        amount,
        after_dead,
        "Koop-Mitspieler-Schaden auf Story-Gegner angewendet"
    );
    Ok(Some(after_vitals))
}

// ---------------------------------------------------------------------------
// v11 Stufe 3: Persistent-Level-Erkennung & Story-Dungeon-Levelwechsel
// ---------------------------------------------------------------------------

const GAMEPLAY_GET_CURRENT_LEVEL_NAME: arcantia_sdk::FunctionRef = arcantia_sdk::FunctionRef {
    full_name: "Function Engine.GameplayStatics.GetCurrentLevelName",
    owner: "Engine.GameplayStatics",
    name: "GetCurrentLevelName",
    signature: "struct FString GetCurrentLevelName(struct UObject* WorldContextObject, bool bRemovePrefixString)",
    flags: "Final|Native|Static|Public|BlueprintCallable",
};

/// Liest auf der Game-Thread den Kurznamen des aktuell geladenen Persistent-Levels (z. B. `"Overland"`).
pub(super) fn current_level_name_now(engine: &Engine, world_context: ObjectPtr) -> Option<String> {
    if in_fast_travel_window() || world_context == 0 || !engine.is_live(world_context) {
        return None;
    }
    let gs_cdo = cdo(engine, engine::gameplay_statics::FULL_NAME).ok()?;
    let mut f = engine.frame(&GAMEPLAY_GET_CURRENT_LEVEL_NAME).ok()?;
    f.set("WorldContextObject", world_context).ok()?;
    f.set_bool("bRemovePrefixString", true).ok()?;
    // SAFETY: Game-Thread, `gs_cdo` und `world_context` geprüft live; wir geben den von UE4
    // zurückgegebenen `FString` nicht manuell frei, da `GetCurrentLevelName` nur alle 2 s auf
    // dem Gruppenleiter mit kleinem Namen (~8–24 Bytes) läuft.
    unsafe { engine.invoke(gs_cdo, &mut f) };
    let arr: RawArray = f.get("ReturnValue").ok()?;
    let name = read_fstring(arr).trim().to_owned();
    (!name.is_empty() && name != "None").then_some(name)
}

/// Öffnet auf einem Mitspieler im `VanillaStory`-Modus ein anderes Persistent-Level (z. B. falls
/// eine Story-Mission per `PhoenixOpenLevel` das Hauptlevel gewechselt hat).
pub(super) fn open_story_level_now(
    engine: &Engine,
    game_instance: ObjectPtr,
    world_context: ObjectPtr,
    level_name: &str,
) -> Result<()> {
    if !engine.is_live(game_instance) || !engine.is_live(world_context) {
        bail!("GameInstance oder WorldContext nicht aktiv");
    }
    mark_fast_travel();
    // SAFETY: Game-Thread.
    let level_fname = unsafe { engine.make_name(level_name) }?;
    let options = UeString::new("");
    let mut open = engine.frame(&phoenix::phoenix_game_instance::functions::PHOENIX_OPEN_LEVEL)?;
    open.set("WorldContextObject", world_context)?;
    open.set("LevelName", level_fname)?;
    open.set_bool("bAbsolute", true)?;
    open.set("OPTIONS", options.as_fstring())?;
    // SAFETY: Game-Thread, `game_instance` & `world_context` geprüft live.
    unsafe { engine.invoke(game_instance, &mut open) };
    info!(level = level_name, "Story-Persistent-Level-Wechsel ausgelöst");
    Ok(())
}
