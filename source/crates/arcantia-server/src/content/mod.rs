//! Conteúdo do mundo definido pelo dono do servidor: **criaturas** (monstros custom), **NPCs**,
//! **pontos de spawn**, **itens** e **feitiços**, em arquivos TOML dentro de `content_dir`
//! (padrão `content/`).
//!
//! - Qualquer `.toml` em qualquer subpasta é lido; cada arquivo pode ter várias entradas
//!   `[[creature]]`, `[[npc]]`, `[[spawn]]`, `[[item]]` e `[[spell]]` (ver [`model`] e
//!   `config/content/README.md`).
//! - Tudo é validado na inicialização ([`validate`]): ids únicos, faixas numéricas, spawns
//!   apontando para entidades existentes, saque e lojas apontando para itens existentes.
//!   Qualquer erro impede o servidor de subir, com a lista completa de problemas e o arquivo
//!   de cada um.
//! - O servidor é a fonte de verdade deste conteúdo: o mundo (`crate::world`) cria as
//!   entidades dos spawns, simula a IA e aplica feitiços, saque e lojas.

pub mod model;
pub mod validate;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

pub use model::{
    AbilityDef, Attitude, ContentFile, CreatureDef, DamageRange, GoldRange, ItemDef, LootDef,
    NpcDef, NpcRole, ShopItem, SpawnDef, SpellDef,
};

/// Conteúdo carregado e validado.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ContentPack {
    pub creatures: BTreeMap<String, CreatureDef>,
    pub npcs: BTreeMap<String, NpcDef>,
    pub spawns: BTreeMap<String, SpawnDef>,
    pub items: BTreeMap<String, ItemDef>,
    pub spells: BTreeMap<String, SpellDef>,
    /// Arquivos lidos.
    pub files: Vec<PathBuf>,
    /// Avisos que não impedem o servidor de subir (ex.: itens implícitos), com o arquivo de origem.
    pub warnings: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum ContentError {
    #[error("não foi possível ler {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("conteúdo inválido:\n  - {}", .0.join("\n  - "))]
    Invalid(Vec<String>),
}

impl ContentPack {
    /// Total de entidades que os spawns ativos colocam no mundo.
    pub fn spawned_entities(&self) -> u32 {
        self.spawns
            .values()
            .filter(|s| s.enabled)
            .map(|s| s.count)
            .sum()
    }

    /// Feitiços como vão para o cliente (`Welcome::spells`), em ordem de id.
    pub fn spell_infos(&self) -> Vec<arcantia_protocol::SpellInfo> {
        self.spells.values().map(SpellDef::info).collect()
    }

    /// Catálogo de itens para o `Welcome` (id → nome).
    pub fn item_infos(&self) -> Vec<arcantia_protocol::ItemInfo> {
        self.items
            .values()
            .map(|i| arcantia_protocol::ItemInfo {
                id: i.id.clone(),
                name: i.name.clone(),
            })
            .collect()
    }

    /// Monta e valida a partir de arquivos já lidos (`(origem, texto)`).
    pub fn from_sources<'a>(
        sources: impl IntoIterator<Item = (PathBuf, &'a str)>,
    ) -> Result<Self, ContentError> {
        let mut pack = Self::default();
        let mut errors = Vec::new();
        let mut origin: BTreeMap<String, PathBuf> = BTreeMap::new();

        for (path, text) in sources {
            let file: ContentFile = match parse_bilingual_toml(text) {
                Ok(f) => f,
                Err(e) => {
                    errors.push(format!("{}: {e}", path.display()));
                    continue;
                }
            };
            let before = errors.len();
            for c in &file.creature {
                validate::creature(c, &mut errors);
            }
            for n in &file.npc {
                validate::npc(n, &mut errors);
            }
            for i in &file.item {
                validate::item(i, &mut errors);
            }
            for sp in &file.spell {
                validate::spell(sp, &mut errors);
            }
            for e in &mut errors[before..] {
                *e = format!("{}: {e}", path.display());
            }
            let mut claim = |kind: &str, id: &str, errors: &mut Vec<String>| {
                if let Some(prev) = origin.insert(format!("{kind}:{id}"), path.clone()) {
                    errors.push(format!(
                        "{}: {kind} \"{id}\" já definido em {}",
                        path.display(),
                        prev.display()
                    ));
                }
            };
            for c in file.creature {
                claim("entidade", &c.id, &mut errors);
                pack.creatures.insert(c.id.clone(), c);
            }
            for n in file.npc {
                claim("entidade", &n.id, &mut errors);
                pack.npcs.insert(n.id.clone(), n);
            }
            for s in file.spawn {
                claim("spawn", &s.id, &mut errors);
                pack.spawns.insert(s.id.clone(), s);
            }
            for i in file.item {
                claim("item", &i.id, &mut errors);
                pack.items.insert(i.id.clone(), i);
            }
            for sp in file.spell {
                claim("feitiço", &sp.id, &mut errors);
                pack.spells.insert(sp.id.clone(), sp);
            }
            pack.files.push(path);
        }

        if pack.spells.len() > validate::MAX_SPELLS {
            errors.push(format!(
                "há {} feitiços; o máximo é {}",
                pack.spells.len(),
                validate::MAX_SPELLS
            ));
        }
        if pack.items.len() > validate::MAX_ITEMS {
            errors.push(format!(
                "há {} itens; o máximo é {}",
                pack.items.len(),
                validate::MAX_ITEMS
            ));
        }
        let items: BTreeSet<&str> = pack.items.keys().map(String::as_str).collect();
        let creatures: Vec<&CreatureDef> = pack.creatures.values().collect();
        let npcs: Vec<&NpcDef> = pack.npcs.values().collect();
        let entity_file = |id: &str| {
            origin
                .get(&format!("entidade:{id}"))
                .map(|p| p.display().to_string())
                .unwrap_or_default()
        };
        // Item citado em saque/loja sem `[[item]]`: vira item implícito (nome = id), com aviso.
        // Mantém compatível o conteúdo de servidores anteriores ao catálogo de itens.
        let mut warnings = Vec::new();
        let mut implicit = BTreeSet::new();
        for c in &creatures {
            for id in validate::item_refs(&[c], &[], &items) {
                warnings.push(format!(
                    "{}: criatura \"{}\": loot.item \"{id}\" não está em [[item]]; usando item implícito",
                    entity_file(&c.id),
                    c.id
                ));
                implicit.insert(id);
            }
        }
        for n in &npcs {
            for id in validate::item_refs(&[], &[n], &items) {
                warnings.push(format!(
                    "{}: NPC \"{}\": shop.item \"{id}\" não está em [[item]]; usando item implícito",
                    entity_file(&n.id),
                    n.id
                ));
                implicit.insert(id);
            }
        }
        let implicit: Vec<String> = implicit.into_iter().map(str::to_owned).collect();

        // Spawns só depois de conhecer todas as entidades (podem estar em outros arquivos).
        let entities: BTreeSet<&str> = pack
            .creatures
            .keys()
            .chain(pack.npcs.keys())
            .map(String::as_str)
            .collect();
        for s in pack.spawns.values() {
            let file = origin
                .get(&format!("spawn:{}", s.id))
                .map(|p| p.display().to_string())
                .unwrap_or_default();
            let before = errors.len();
            validate::spawn(s, &entities, &mut errors);
            for e in &mut errors[before..] {
                *e = format!("{file}: {e}");
            }
        }

        for id in implicit {
            pack.items.insert(
                id.clone(),
                ItemDef {
                    name: id.clone(),
                    id,
                    description: String::new(),
                    max_stack: 99,
                    value: 0,
                },
            );
        }
        pack.warnings = warnings;

        if errors.is_empty() {
            Ok(pack)
        } else {
            Err(ContentError::Invalid(errors))
        }
    }

    /// Lê todos os `.toml` de `dir` (recursivo, em ordem alfabética). Pasta ausente = vazio.
    pub fn load(dir: &Path) -> Result<Self, ContentError> {
        if !dir.exists() {
            return Ok(Self::default());
        }
        let mut paths = Vec::new();
        collect_toml(dir, &mut paths)?;
        paths.sort();
        let mut texts = Vec::with_capacity(paths.len());
        for path in paths {
            let text = std::fs::read_to_string(&path).map_err(|source| ContentError::Io {
                path: path.clone(),
                source,
            })?;
            texts.push((path, text));
        }
        Self::from_sources(texts.iter().map(|(p, t)| (p.clone(), t.as_str())))
    }
}

fn collect_toml(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), ContentError> {
    let entries = std::fs::read_dir(dir).map_err(|source| ContentError::Io {
        path: dir.to_path_buf(),
        source,
    })?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_toml(&path, out)?;
        } else if path.extension().is_some_and(|e| e == "toml") {
            out.push(path);
        }
    }
    Ok(())
}

/// Parst eine TOML-Datei und führt optionale englische Übersetzungsfelder (`name_en`,
/// `description_en`, `text_en`, `dialogue_en`) vor der `#[serde(deny_unknown_fields)]`-Prüfung
/// automatisch mit ihrem Basisfeld über [`arcantia_protocol::BILINGUAL_SEP`] (`" :: "`) zusammen.
///
/// Dadurch bleiben Tippfehler-Prüfungen zu 100 % scharf, während Übersetzungen komplett optional
/// sind (fehlt `*_en` oder hat `dialogue_en` weniger Zeilen, greift automatisch der Basistext).
pub(crate) fn parse_bilingual_toml<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, String> {
    let mut value: toml::Value = toml::from_str(text).map_err(|e| e.to_string())?;
    merge_bilingual_value(&mut value)?;
    value.try_into().map_err(|e: toml::de::Error| e.to_string())
}

fn merge_bilingual_value(value: &mut toml::Value) -> Result<(), String> {
    match value {
        toml::Value::Table(table) => {
            for (base_key, en_key) in [
                ("name", "name_en"),
                ("description", "description_en"),
                ("text", "text_en"),
            ] {
                if let Some(en_val) = table.remove(en_key) {
                    let Some(en_str) = en_val.as_str() else {
                        return Err(format!("Feld `{en_key}` muss ein Text (String) sein"));
                    };
                    let en_trim = en_str.trim();
                    if !en_trim.is_empty() {
                        match table.get_mut(base_key) {
                            Some(toml::Value::String(base_str)) => {
                                *base_str =
                                    arcantia_protocol::make_bilingual(base_str, Some(en_trim));
                            }
                            None => {
                                table.insert(
                                    base_key.to_owned(),
                                    toml::Value::String(en_trim.to_owned()),
                                );
                            }
                            _ => {
                                return Err(format!(
                                    "Feld `{base_key}` muss ein Text (String) sein"
                                ));
                            }
                        }
                    }
                }
            }
            if let Some(en_diag) = table.remove("dialogue_en") {
                let Some(en_arr) = en_diag.as_array() else {
                    return Err("Feld `dialogue_en` muss eine Liste von Texten sein".into());
                };
                let mut en_lines = Vec::with_capacity(en_arr.len());
                for item in en_arr {
                    let Some(s) = item.as_str() else {
                        return Err(
                            "Jeder Eintrag in `dialogue_en` muss ein Text (String) sein".into()
                        );
                    };
                    en_lines.push(s);
                }
                if let Some(base_diag) = table.get_mut("dialogue") {
                    let Some(base_arr) = base_diag.as_array_mut() else {
                        return Err("Feld `dialogue` muss eine Liste von Texten sein".into());
                    };
                    for (i, base_item) in base_arr.iter_mut().enumerate() {
                        if let (Some(toml::Value::String(de)), Some(en)) =
                            (Some(base_item), en_lines.get(i))
                        {
                            *de = arcantia_protocol::make_bilingual(de, Some(en));
                        }
                    }
                }
            }
            for (_, child) in table.iter_mut() {
                merge_bilingual_value(child)?;
            }
            Ok(())
        }
        toml::Value::Array(arr) => {
            for item in arr {
                merge_bilingual_value(item)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests;
