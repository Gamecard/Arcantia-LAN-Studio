//! Entrada no mundo do servidor sem passar por logos, menu e introdução.
//!
//! Sequência conferida no jogo real (conteúdo 1613387), na game thread e com o mapa de
//! abertura (`RootLevel`) vivo:
//!
//! 1. `SaveManager`: bloquear o save local;
//! 2. `PhoenixGameInstance.NewGame(bInIsIntro = false)`: zera o estado de jogo. O `true` que ele
//!    devolve **não** significa que viajou (idem `PlayOverland`);
//! 3. `PhoenixGameInstance.SetPlayingFromFrontend()`;
//! 4. `PhoenixGameInstance.PhoenixOpenLevel(RootLevel_C, "Overland", absoluta, "")`: a viagem.
//!
//! Funciona assim que o personagem do `RootLevel` existe, antes de qualquer tela, e sem nenhum
//! save no computador. Conta nova passa antes pelo criador do jogo
//! (`RootLevel_C.TransitionToAvatarCreator`), que só pode ser aberto com a tela de título
//! pronta: antes disso o jogo trava. `RootLevel_C.AvatarFinalized` avisa que o jogador
//! confirmou; viajar nesse momento substitui a introdução.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result, bail};
use arcantia_sdk::{persistentdata, phoenix, rootlevel};
use tracing::{debug, info, warn};

use super::calls::{block_saves_now, cdo, in_fast_travel_window, is_character_loading_now, is_fast_traveling_now};
use crate::ue::call::UeString;
use crate::ue::{Engine, ObjectPtr, hooks};

/// Temporärer Slot-Name für `UPersistentData::GameDBSave` / `GameDBLoad` (wird nach jeder
/// Nutzung sofort wieder von der Platte gelöscht; Singleplayer-Slots bleiben unberührt).
const TMP_GAME_STATE_SLOT: &str = "_arcantia_session_tmp";
const PROBE_GAME_STATE_SLOT: &str = "_arcantia_probe_dir";

/// Gecachtes Zielverzeichnis (`%LOCALAPPDATA%\Hogwarts Legacy\Saved\SaveGames\<account_id>`).
static GAME_SAVE_DIR: Mutex<Option<PathBuf>> = Mutex::new(None);

pub(super) const PERSISTENT_DATA_GET_INSTANCE: arcantia_sdk::FunctionRef =
    arcantia_sdk::FunctionRef {
        full_name: "Function PersistentData.PersistentData.GetInstance",
        owner: "PersistentData.PersistentData",
        name: "GetInstance",
        signature: "struct UPersistentData* GetInstance()",
        flags: "Final|Native|Static|Public|BlueprintCallable|BlueprintPure",
    };

pub(super) const PERSISTENT_DATA_GAME_DB_SAVE: arcantia_sdk::FunctionRef =
    arcantia_sdk::FunctionRef {
        full_name: "Function PersistentData.PersistentData.GameDBSave",
        owner: "PersistentData.PersistentData",
        name: "GameDBSave",
        signature: "void GameDBSave(struct FString SaveFileNameOverride)",
        flags: "Final|Exec|Native|Public",
    };

pub(super) const PERSISTENT_DATA_GAME_DB_LOAD: arcantia_sdk::FunctionRef =
    arcantia_sdk::FunctionRef {
        full_name: "Function PersistentData.PersistentData.GameDBLoad",
        owner: "PersistentData.PersistentData",
        name: "GameDBLoad",
        signature: "void GameDBLoad(struct FString SaveFileNameOverride)",
        flags: "Final|Exec|Native|Public",
    };

fn save_games_root() -> Option<PathBuf> {
    let local_app_data = std::env::var_os("LOCALAPPDATA")?;
    Some(
        PathBuf::from(local_app_data)
            .join("Hogwarts Legacy")
            .join("Saved")
            .join("SaveGames"),
    )
}

fn find_sav_in_save_games(file_name: &str) -> Option<PathBuf> {
    if let Ok(guard) = GAME_SAVE_DIR.lock()
        && let Some(dir) = guard.as_ref()
    {
        let direct = dir.join(file_name);
        if direct.is_file() {
            return Some(direct);
        }
    }
    let root = save_games_root()?;
    let direct = root.join(file_name);
    if direct.is_file() {
        return Some(direct);
    }
    let entries = std::fs::read_dir(&root).ok()?;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            let candidate = p.join(file_name);
            if candidate.is_file() {
                if let Ok(mut guard) = GAME_SAVE_DIR.lock() {
                    *guard = Some(p);
                }
                return Some(candidate);
            }
        }
    }
    None
}

fn persistent_data_instance_now(engine: &Engine) -> Result<ObjectPtr> {
    let pd_cdo = cdo(engine, persistentdata::persistent_data::FULL_NAME)?;
    let mut f = engine.frame(&PERSISTENT_DATA_GET_INSTANCE)?;
    // SAFETY: game thread; statische Methode auf CDO.
    unsafe { engine.invoke(pd_cdo, &mut f) };
    let inst: ObjectPtr = f.get("ReturnValue")?;
    if inst == 0 || !engine.is_live(inst) {
        bail!("UPersistentData::GetInstance lieferte keinen lebenden Zeiger");
    }
    Ok(inst)
}

fn invoke_game_db_save_now(engine: &Engine, slot_name: &str) -> Result<()> {
    let inst = persistent_data_instance_now(engine)?;
    let arg = UeString::new(slot_name);
    let mut f = engine.frame(&PERSISTENT_DATA_GAME_DB_SAVE)?;
    f.set("SaveFileNameOverride", arg.as_fstring())?;
    // SAFETY: game thread; inst lebt, arg lebt bis Ende des Aufrufs.
    unsafe { engine.invoke(inst, &mut f) };
    Ok(())
}

fn invoke_game_db_load_now(engine: &Engine, slot_name: &str) -> Result<()> {
    let inst = persistent_data_instance_now(engine)?;
    let arg = UeString::new(slot_name);
    let mut f = engine.frame(&PERSISTENT_DATA_GAME_DB_LOAD)?;
    f.set("SaveFileNameOverride", arg.as_fstring())?;
    // SAFETY: game thread; inst lebt, arg lebt bis Ende des Aufrufs.
    unsafe { engine.invoke(inst, &mut f) };
    Ok(())
}

fn resolve_save_dir_now(engine: &Engine) -> Result<PathBuf> {
    if let Ok(guard) = GAME_SAVE_DIR.lock()
        && let Some(dir) = guard.as_ref()
        && dir.is_dir()
    {
        return Ok(dir.clone());
    }
    // Einmaliger kurzer Probe-Export ermittelt garantiert den aktiven Account-Unterordner
    // (funktioniert auf Steam/Epic unter Linux/Proton und Windows ohne Hardcoding).
    let probe_file = format!("{PROBE_GAME_STATE_SLOT}.sav");
    invoke_game_db_save_now(engine, PROBE_GAME_STATE_SLOT)?;
    let found = find_sav_in_save_games(&probe_file)
        .context("SaveGames-Zielordner über GameDBSave-Probe nicht gefunden")?;
    let dir = found
        .parent()
        .map(Path::to_path_buf)
        .context("Probe-Datei ohne Elternverzeichnis")?;
    let _ = std::fs::remove_file(&found);
    if let Ok(mut guard) = GAME_SAVE_DIR.lock() {
        *guard = Some(dir.clone());
    }
    Ok(dir)
}

/// Exportiert die komplette Hogwarts-Legacy-In-Memory-SQLite-Datenbank synchron über
/// `UPersistentData::GameDBSave`, liest die temporäre `.sav` ein und löscht sie sofort wieder.
/// Lokale Singleplayer-Spielstände und `SaveGameList.sav` bleiben vollständig unberührt.
pub(super) fn export_game_db_raw_now(engine: &Engine, actor: ObjectPtr) -> Result<Option<Vec<u8>>> {
    if is_fast_traveling_now(engine)
        || in_fast_travel_window()
        || is_character_loading_now(engine, actor)
    {
        return Ok(None);
    }
    invoke_game_db_save_now(engine, TMP_GAME_STATE_SLOT)?;
    let file_name = format!("{TMP_GAME_STATE_SLOT}.sav");
    let path = find_sav_in_save_games(&file_name)
        .context("temporäre GameDBSave-Datei wurde nicht gefunden")?;
    let read_res = std::fs::read(&path);
    let _ = std::fs::remove_file(&path);
    let bytes = read_res.with_context(|| format!("Konnte {} nicht lesen", path.display()))?;
    if bytes.is_empty() {
        return Ok(None);
    }
    Ok(Some(bytes))
}

/// Lädt eine vom Server gespeicherte Hogwarts-Legacy-In-Memory-DB über `UPersistentData::GameDBLoad`
/// direkt in den Arbeitsspeicher und löscht die temporäre `.sav` sofort wieder.
pub(super) fn import_game_db_raw_now(engine: &Engine, raw_bytes: &[u8]) -> Result<()> {
    if raw_bytes.is_empty() {
        return Ok(());
    }
    let dir = resolve_save_dir_now(engine)?;
    let path = dir.join(format!("{TMP_GAME_STATE_SLOT}.sav"));
    std::fs::write(&path, raw_bytes)
        .with_context(|| format!("Konnte temporäre Datei {} nicht schreiben", path.display()))?;
    let res = invoke_game_db_load_now(engine, TMP_GAME_STATE_SLOT);
    let _ = std::fs::remove_file(&path);
    res?;
    info!(
        raw_bytes = raw_bytes.len(),
        "gespeicherter Server-Vollspielstand über GameDBLoad in den Spiel-RAM geladen"
    );
    Ok(())
}

/// Mapa de abertura do jogo: logos, título, menu e criador de personagem.
pub(super) const FRONT_END_WORLD: &str = "RootLevel";
/// Mapa do mundo aberto.
const OPEN_WORLD: &str = "Overland";
/// Classes (nome curto) que denunciam cada tela.
pub(super) const ROOT_LEVEL_CLASS: &str = "RootLevel_C";
pub(super) const TITLE_WIDGET: &str = "UI_BP_StartPage_C";
pub(super) const CREATOR_WIDGET: &str = "UI_BP_AvatarCreator_C";
pub(super) const LOADING_WIDGET: &str = "UI_BP_NewLoadingScreen_C";
/// Índices de personagem local conferidos em `PersistentData`.
const MAX_LOCAL_CHARACTERS: i32 = 64;

static CREATOR_FINISHED: AtomicBool = AtomicBool::new(false);

/// Observador (game thread) de `RootLevel_C.AvatarFinalized`.
fn on_avatar_finalized(_this: usize, _params: usize) {
    CREATOR_FINISHED.store(true, Ordering::Release);
}

/// `true` uma vez por personagem confirmado.
pub(super) fn take_creator_finished() -> bool {
    CREATOR_FINISHED.swap(false, Ordering::AcqRel)
}

/// O jogador já passou pelas telas de primeira execução (idioma, contrato, brilho)?
fn has_ever_launched(engine: &Engine) -> Result<bool> {
    use persistentdata::persistent_data::{FULL_NAME, functions};

    let data = cdo(engine, FULL_NAME)?;
    let mut frame = engine.frame(&functions::HAS_EVER_LAUNCHED_GAME)?;
    // SAFETY: game thread (contrato do módulo); função estática chamada no CDO.
    unsafe { engine.invoke(data, &mut frame) };
    frame.get_bool("ReturnValue")
}

/// Índices de personagem em uso na lista local do jogador.
pub(super) fn local_characters_now(engine: &Engine) -> Result<Vec<i32>> {
    use persistentdata::persistent_data::{FULL_NAME, functions};

    let data = cdo(engine, FULL_NAME)?;
    let mut used = Vec::new();
    for id in 0..MAX_LOCAL_CHARACTERS {
        let mut frame = engine.frame(&functions::GET_IS_PLAYABLE_CHARACTER_USED)?;
        frame.set("CharacterID", id)?;
        // SAFETY: game thread; função estática chamada no CDO.
        unsafe { engine.invoke(data, &mut frame) };
        if frame.get_bool("ReturnValue")? {
            used.push(id);
        }
    }
    Ok(used)
}

/// Tira da lista local o personagem que o jogo criou só para esta sessão (o de verdade vive no
/// servidor). Nunca toca nos que já existiam (`known`).
pub(super) fn forget_session_character_now(engine: &Engine, known: &[i32]) -> Result<()> {
    use persistentdata::persistent_data::{FULL_NAME, functions};

    let data = cdo(engine, FULL_NAME)?;
    let mut current = engine.frame(&functions::GET_CURRENT_PLAYER_ID)?;
    // SAFETY: game thread; função estática chamada no CDO.
    unsafe { engine.invoke(data, &mut current) };
    let id: i32 = current.get("ReturnValue")?;
    if id < 0 || known.contains(&id) || !local_characters_now(engine)?.contains(&id) {
        return Ok(());
    }
    let mut remove = engine.frame(&functions::REMOVE_PLAYABLE_CHARACTER)?;
    remove.set("CharacterID", id)?;
    remove.set_bool("bSaveFileListAsync", true)?;
    // SAFETY: game thread; função estática chamada no CDO.
    unsafe { engine.invoke(data, &mut remove) };
    info!(
        id,
        ok = remove.get_bool("ReturnValue")?,
        "personagem temporário removido da lista local do jogo"
    );
    Ok(())
}

/// Viaja para o mundo aberto. `created` = acabou de sair do criador (o estado novo já existe).
/// Wenn `saved_game_db` gesetzt ist, wird der komplette gespeicherte Server-Spielstand direkt
/// nach `NewGame(false)` und vor `PhoenixOpenLevel("Overland")` in den RAM geladen.
pub(super) fn start_world_now(
    engine: &Engine,
    instance: ObjectPtr,
    root_level: ObjectPtr,
    title_seen: bool,
    created: bool,
    saved_game_db: Option<Vec<u8>>,
) -> Result<()> {
    use phoenix::phoenix_game_instance::functions;

    // A tarefa pode ter esperado na fila enquanto o mapa trocava.
    if !engine.is_live(root_level) || !engine.is_live(instance) {
        bail!("o mapa de abertura não está mais carregado");
    }
    if !title_seen && !has_ever_launched(engine)? {
        bail!("primeira execução do jogo neste computador: conclua as telas iniciais");
    }
    if !block_saves_now(engine)? {
        warn!("o jogo não confirmou o bloqueio do save local");
    }
    if !created {
        let mut new_game = engine.frame(&functions::NEW_GAME)?;
        new_game.set_bool("bInIsIntro", false)?;
        // SAFETY: game thread; instância viva (conferida acima).
        unsafe { engine.invoke(instance, &mut new_game) };
        if let Some(raw_db) = saved_game_db
            && let Err(e) = import_game_db_raw_now(engine, &raw_db)
        {
            warn!("Server-Vollspielstand konnte nicht geladen werden (starte mit Basis-Zustand): {e:#}");
        }
    }
    let mut playing = engine.frame(&functions::SET_PLAYING_FROM_FRONTEND)?;
    // SAFETY: idem.
    unsafe { engine.invoke(instance, &mut playing) };

    // SAFETY: game thread (contrato do módulo).
    let level = unsafe { engine.make_name(OPEN_WORLD) }?;
    let options = UeString::new("");
    let mut open = engine.frame(&functions::PHOENIX_OPEN_LEVEL)?;
    open.set("WorldContextObject", root_level)?;
    open.set("LevelName", level)?;
    open.set_bool("bAbsolute", true)?;
    open.set("OPTIONS", options.as_fstring())?;
    // SAFETY: game thread; `root_level` vivo e `options` válida até o fim da chamada.
    unsafe { engine.invoke(instance, &mut open) };
    info!(created, "viagem para o mundo do servidor pedida");
    Ok(())
}

/// Passa a observar o fim do criador. Chame fora da game thread, com o `RootLevel` vivo.
pub(super) fn watch_creator(engine: &Engine) -> Result<()> {
    let finalized = engine.frame(&rootlevel::root_level_c::functions::AVATAR_FINALIZED)?;
    engine.ensure_actor_hook();
    hooks::watch(finalized.function, on_avatar_finalized, hooks::Phase::Pre)
        .context("observar RootLevel_C.AvatarFinalized")
}

/// Abre o criador de personagem do jogo. Só com a tela de título pronta.
pub(super) fn open_creator_now(engine: &Engine, root_level: ObjectPtr) -> Result<()> {
    if !engine.is_live(root_level) {
        bail!("o mapa de abertura não está mais carregado");
    }
    block_saves_now(engine)?;
    let mut frame =
        engine.frame(&rootlevel::root_level_c::functions::TRANSITION_TO_AVATAR_CREATOR)?;
    frame.set_bool("bCanBackOut", false)?;
    // SAFETY: game thread; `root_level` vivo (conferido acima).
    unsafe { engine.invoke(root_level, &mut frame) };
    info!("criador de personagem do jogo aberto");
    Ok(())
}

/// Devolve o controle ao jogador: sem a história, o jogo às vezes deixa o personagem preso em
/// modo de cutscene logo depois de um jogo novo.
pub(super) fn leave_cinematic_now(engine: &Engine, player: ObjectPtr) -> Result<()> {
    let mut frame =
        engine.frame(&phoenix::biped_player::functions::PUT_PLAYER_INTO_CINEMATIC_STATE)?;
    frame.set_bool("bFlag", false)?;
    frame.set_bool("bAlterAbilities", true)?;
    // SAFETY: game thread; o chamador conferiu que o personagem está vivo.
    unsafe { engine.invoke(player, &mut frame) };
    debug!("personagem tirado do modo de cutscene");
    Ok(())
}

/// Nome do personagem no jogo (legendas, menu). Sem isto aparece "FirstName LastName".
pub(super) fn set_name_now(engine: &Engine, ui_manager: ObjectPtr, name: &str) -> Result<()> {
    let (first, last) = name.split_once(' ').unwrap_or((name, ""));
    let (first, last) = (UeString::new(first), UeString::new(last));
    let mut frame =
        engine.frame(&phoenix::ui_manager::functions::SET_PLAYER_FIRST_AND_LAST_NAME)?;
    frame.set("PlayerFirstName", first.as_fstring())?;
    frame.set("PlayerLastName", last.as_fstring())?;
    // SAFETY: game thread; instância viva (conferida pelo chamador). Os textos vivem até o fim
    // da chamada e o jogo os copia.
    unsafe { engine.invoke(ui_manager, &mut frame) };
    Ok(())
}

/// Casa do jogador no estado do jogo (uniforme, salão comunal, falas).
pub(super) fn set_house_now(engine: &Engine, ui_manager: ObjectPtr, house: u8) -> Result<bool> {
    let mut frame = engine.frame(&phoenix::ui_manager::functions::SET_PLAYER_HOUSE_ENUM)?;
    frame.set::<u8>("House", house)?;
    // SAFETY: game thread; instância viva (conferida pelo chamador).
    unsafe { engine.invoke(ui_manager, &mut frame) };
    frame.get_bool("ReturnValue")
}

pub(super) const AVA_AUDIO_STATICS: &str = "Phoenix.AvaAudioGameplayStatics";
pub(super) const SET_PLAYER_GENDER_VOICE: arcantia_sdk::FunctionRef = arcantia_sdk::FunctionRef {
    full_name: "Function Phoenix.AvaAudioGameplayStatics.SetPlayerGenderVoice",
    owner: "Phoenix.AvaAudioGameplayStatics",
    name: "SetPlayerGenderVoice",
    signature: "bool SetPlayerGenderVoice(enum class EGenderVoice NewGenderVoice)",
    flags: "Final|Native|Static|Public|BlueprintCallable",
};
pub(super) const GET_PLAYER_GENDER_VOICE: arcantia_sdk::FunctionRef = arcantia_sdk::FunctionRef {
    full_name: "Function Phoenix.AvaAudioGameplayStatics.GetPlayerGenderVoice",
    owner: "Phoenix.AvaAudioGameplayStatics",
    name: "GetPlayerGenderVoice",
    signature: "enum class EGenderVoice GetPlayerGenderVoice()",
    flags: "Final|Native|Static|Public|BlueprintCallable",
};
pub(super) const SAVE_MANAGER_SET_RIG_GENDER: arcantia_sdk::FunctionRef =
    arcantia_sdk::FunctionRef {
        full_name: "Function Phoenix.SaveManager.SetCurrentRigGender",
        owner: "Phoenix.SaveManager",
        name: "SetCurrentRigGender",
        signature: "bool SetCurrentRigGender(struct FString RigGender)",
        flags: "Final|Native|Static|Public|BlueprintCallable",
    };

/// Setzt Spieler-Geschlecht, Rig-Gender, Pronomen und die echte Wwise-Stimme
/// (`AvaAudioGameplayStatics.SetPlayerGenderVoice`), damit weibliche Charaktere (`gender == 1`)
/// nach einem Neustart Körper-Rig und Stimme zuverlässig behalten.
pub(super) fn set_gender_and_voice_now(
    engine: &Engine,
    ui_manager: Option<ObjectPtr>,
    gender: u8,
) {
    let label = if gender == 1 { "Female" } else { "Male" };
    let label_ue = UeString::new(label);

    if let Ok(save_mgr) = cdo(engine, phoenix::save_manager::FULL_NAME)
        && let Ok(mut frame) = engine.frame(&SAVE_MANAGER_SET_RIG_GENDER)
        && frame.set("RigGender", label_ue.as_fstring()).is_ok()
    {
        // SAFETY: game thread; statische Methode auf CDO; label_ue lebt bis nach invoke.
        unsafe { engine.invoke(save_mgr, &mut frame) };
        let ok = frame.get_bool("ReturnValue").unwrap_or(false);
        debug!(rig_gender = label, ok, "SaveManager.SetCurrentRigGender angewendet");
    }

    if let Ok(audio) = cdo(engine, AVA_AUDIO_STATICS) {
        let before = engine.frame(&GET_PLAYER_GENDER_VOICE).ok().and_then(|mut f| {
            // SAFETY: game thread; statische Methode auf CDO.
            unsafe { engine.invoke(audio, &mut f) };
            f.get::<u8>("ReturnValue").ok()
        });
        let ok = engine
            .frame(&SET_PLAYER_GENDER_VOICE)
            .ok()
            .and_then(|mut f| {
                f.set::<u8>("NewGenderVoice", gender).ok()?;
                // SAFETY: game thread; statische Methode auf CDO.
                unsafe { engine.invoke(audio, &mut f) };
                f.get_bool("ReturnValue").ok()
            })
            .unwrap_or(false);
        let after = engine.frame(&GET_PLAYER_GENDER_VOICE).ok().and_then(|mut f| {
            // SAFETY: game thread; statische Methode auf CDO.
            unsafe { engine.invoke(audio, &mut f) };
            f.get::<u8>("ReturnValue").ok()
        });
        info!(
            wanted = gender,
            before = ?before,
            ok,
            after = ?after,
            "AvaAudioGameplayStatics.SetPlayerGenderVoice angewendet"
        );
    } else {
        warn!("AvaAudioGameplayStatics CDO nicht gefunden");
    }

    if let Some(ui) = ui_manager.filter(|p| engine.is_live(*p))
        && let Ok(mut frame) = engine.frame(&phoenix::ui_manager::functions::SET_PLAYER_GENDER)
        && frame.set("Gender", label_ue.as_fstring()).is_ok()
    {
        // SAFETY: game thread; ui_manager vivo; label_ue vive até o fim da chamada.
        unsafe { engine.invoke(ui, &mut frame) };
        let ok = frame.get_bool("ReturnValue").unwrap_or(false);
        info!(gender = label, ok, "UIManager.SetPlayerGender angewendet");
    }

    if let Ok(bp) = cdo(engine, phoenix::biped_player::FULL_NAME)
        && let Ok(mut frame) =
            engine.frame(&phoenix::biped_player::functions::SET_PLAYER_GENDER_PRONOUN)
        && frame.set::<u8>("NewGenderPronoun", gender).is_ok()
    {
        // SAFETY: game thread; statische Methode auf CDO.
        unsafe { engine.invoke(bp, &mut frame) };
        let ok = frame.get_bool("ReturnValue").unwrap_or(false);
        debug!(pronoun = gender, ok, "Biped_Player.SetPlayerGenderPronoun angewendet");
    }
}
