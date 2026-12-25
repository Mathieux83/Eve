use super::*;

// ---------------------------------------------------------------------------
// T10 F1 : monitoring système Eve (eve-system.json, schéma bridge-t10)
// ---------------------------------------------------------------------------

/// Snapshot système de la VM d'Eve, parsé depuis `eve-system.json`.
/// Tous les champs sont tolérants : absent/null -> défaut, jamais de panic.
/// Schéma réel (bridge-t10) : `per_core_pct` = (number|null)[] de longueur
/// == cores (tout null au premier échantillon), `global_pct` null au
/// premier tick, `processes` nullable, `free_bytes` = f_bavail,
/// `used_bytes` = total - f_bfree.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct EveSystem {
    pub schema: Option<i64>,
    pub generated_at: Option<DateTime<FixedOffset>>,
    pub host: EveHost,
    pub cpu: EveCpu,
    pub memory: EveMemory,
    pub disks: Vec<EveDisk>,
    pub gpu: Option<EveGpu>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct EveHost {
    pub hostname: String,
    pub os: String,
    pub uptime_s: Option<u64>,
    pub processes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct EveCpu {
    pub cores: usize,
    pub global_pct: Option<f64>,
    pub per_core_pct: Vec<Option<f64>>,
    pub load1: Option<f64>,
    pub load5: Option<f64>,
    pub load15: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct EveMemory {
    pub total_kb: Option<u64>,
    pub available_kb: Option<u64>,
    pub used_kb: Option<u64>,
    pub swap_total_kb: Option<u64>,
    pub swap_free_kb: Option<u64>,
    pub mem_total_kb: Option<u64>,
    pub balloon_kb: Option<u64>,
    pub mem_available_kb: Option<u64>,
    pub mem_used_effective_pct: Option<f64>,
    pub swap_used_pct: Option<f64>,
    pub zswapped_kb: Option<u64>,
    pub zswap_kb: Option<u64>,
    pub psi_memory_some_avg60: Option<f64>,
    pub psi_cpu_some_avg60: Option<f64>,
    pub total_effective_kb: Option<u64>,
    pub used_effective_kb: Option<u64>,
    pub ram_pressure_alert: bool,
}

impl EveMemory {
    /// Total RAM réellement disponible pour la VM : MemTotal - Balloon
    /// (la part réservée par l'hôte n'est jamais comptée comme utilisée).
    pub fn ram_total_effective_kb(&self) -> Option<u64> {
        if let Some(total) = self.total_effective_kb.filter(|t| *t > 0) {
            return Some(total);
        }
        let total = self.mem_total_kb.or(self.total_kb)?;
        total
            .checked_sub(self.balloon_kb.unwrap_or(0))
            .filter(|t| *t > 0)
    }

    pub fn ram_available_kb(&self) -> Option<u64> {
        self.mem_available_kb.or(self.available_kb)
    }

    /// Utilisé effectif : jamais `used_kb / total_kb` (21 % faux sur
    /// l'exemple réel : used_kb est effectif, total_kb est le MemTotal brut).
    pub fn ram_used_effective_kb(&self) -> Option<u64> {
        if let Some(used) = self.used_effective_kb {
            return Some(used);
        }
        let total = self.ram_total_effective_kb()?;
        let available = self.ram_available_kb()?;
        Some(total.saturating_sub(available))
    }

    /// Pourcentage de la jauge RAM : `mem_used_effective_pct` du bridge,
    /// sinon recalculé sur le couple effectif (jamais le naïf balloon).
    pub fn ram_pct_effective(&self) -> Option<f64> {
        if let Some(pct) = self.mem_used_effective_pct.filter(|p| p.is_finite()) {
            return Some(pct.clamp(0.0, 100.0));
        }
        let total = self.ram_total_effective_kb().filter(|t| *t > 0)?;
        let used = self.ram_used_effective_kb()?;
        Some((used as f64 / total as f64 * 100.0).clamp(0.0, 100.0))
    }

    pub fn swap_used_kb(&self) -> Option<u64> {
        match (self.swap_total_kb, self.swap_free_kb) {
            (Some(total), Some(free)) => Some(total.saturating_sub(free)),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct EveDisk {
    pub mount: String,
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub free_bytes: u64,
}

impl EveDisk {
    pub fn pct(&self) -> Option<f64> {
        if self.total_bytes == 0 {
            None
        } else {
            Some((self.used_bytes as f64 / self.total_bytes as f64 * 100.0).clamp(0.0, 100.0))
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct EveGpu {
    pub name: String,
    pub usage_pct: Option<f64>,
    pub vram_used_mb: Option<u64>,
    pub vram_total_mb: Option<u64>,
    pub temp_c: Option<f64>,
}

/// Désérialiseur tolérant : `null` retombe sur le défaut du type
/// (fix review : `#[serde(default)]` seul rejetait tout le
/// snapshot sur un null de champ non-Option). Un type faux reste
/// une erreur propre.
pub(super) fn de_null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

#[derive(Deserialize, Default)]
pub(super) struct RawEveSystem {
    #[serde(default)]
    pub(super) schema: Option<i64>,
    #[serde(default)]
    pub(super) generated_at: Option<String>,
    #[serde(default, deserialize_with = "de_null_default")]
    pub(super) host: RawEveHost,
    #[serde(default, deserialize_with = "de_null_default")]
    pub(super) cpu: RawEveCpu,
    #[serde(default, deserialize_with = "de_null_default")]
    pub(super) memory: RawEveMemory,
    #[serde(default, deserialize_with = "de_null_default")]
    pub(super) disks: Vec<RawEveDisk>,
    #[serde(default)]
    pub(super) gpu: Option<RawEveGpu>,
}

#[derive(Deserialize, Default)]
pub(super) struct RawEveHost {
    #[serde(default, deserialize_with = "de_null_default")]
    pub(super) hostname: String,
    #[serde(default, deserialize_with = "de_null_default")]
    pub(super) os: String,
    #[serde(default)]
    pub(super) uptime_s: Option<u64>,
    #[serde(default)]
    pub(super) processes: Option<u64>,
}

#[derive(Deserialize, Default)]
pub(super) struct RawEveCpu {
    #[serde(default, deserialize_with = "de_null_default")]
    pub(super) cores: usize,
    #[serde(default)]
    pub(super) global_pct: Option<f64>,
    #[serde(default, deserialize_with = "de_null_default")]
    pub(super) per_core_pct: Vec<Option<f64>>,
    #[serde(default)]
    pub(super) load1: Option<f64>,
    #[serde(default)]
    pub(super) load5: Option<f64>,
    #[serde(default)]
    pub(super) load15: Option<f64>,
}

#[derive(Deserialize, Default)]
pub(super) struct RawEveMemory {
    #[serde(default)]
    pub(super) total_kb: Option<u64>,
    #[serde(default)]
    pub(super) available_kb: Option<u64>,
    #[serde(default)]
    pub(super) used_kb: Option<u64>,
    #[serde(default)]
    pub(super) swap_total_kb: Option<u64>,
    #[serde(default)]
    pub(super) swap_free_kb: Option<u64>,
    #[serde(default)]
    pub(super) mem_total_kb: Option<u64>,
    #[serde(default)]
    pub(super) balloon_kb: Option<u64>,
    #[serde(default)]
    pub(super) mem_available_kb: Option<u64>,
    #[serde(default)]
    pub(super) mem_used_effective_pct: Option<f64>,
    #[serde(default)]
    pub(super) swap_used_pct: Option<f64>,
    #[serde(default)]
    pub(super) zswapped_kb: Option<u64>,
    #[serde(default)]
    pub(super) zswap_kb: Option<u64>,
    #[serde(default)]
    pub(super) psi_memory_some_avg60: Option<f64>,
    #[serde(default)]
    pub(super) psi_cpu_some_avg60: Option<f64>,
    #[serde(default)]
    pub(super) total_effective_kb: Option<u64>,
    #[serde(default)]
    pub(super) used_effective_kb: Option<u64>,
    #[serde(default, deserialize_with = "de_null_default")]
    pub(super) ram_pressure_alert: bool,
}

#[derive(Deserialize, Default)]
pub(super) struct RawEveDisk {
    #[serde(default, deserialize_with = "de_null_default")]
    pub(super) mount: String,
    #[serde(default, deserialize_with = "de_null_default")]
    pub(super) total_bytes: u64,
    #[serde(default, deserialize_with = "de_null_default")]
    pub(super) used_bytes: u64,
    #[serde(default, deserialize_with = "de_null_default")]
    pub(super) free_bytes: u64,
}

#[derive(Deserialize, Default)]
pub(super) struct RawEveGpu {
    #[serde(default, deserialize_with = "de_null_default")]
    pub(super) name: String,
    #[serde(default)]
    pub(super) usage_pct: Option<f64>,
    #[serde(default)]
    pub(super) vram_used_mb: Option<u64>,
    #[serde(default)]
    pub(super) vram_total_mb: Option<u64>,
    #[serde(default)]
    pub(super) temp_c: Option<f64>,
}

pub(super) fn clean_pct(value: Option<f64>) -> Option<f64> {
    value.filter(|v| v.is_finite())
}

/// Parse `eve-system.json` (T10 F1). JSON invalide -> erreur explicite ;
/// champs absents/null tolérés (défauts), jamais de panic.
pub fn parse_eve_system(json: &str) -> Result<EveSystem, String> {
    let raw: RawEveSystem =
        serde_json::from_str(json).map_err(|e| format!("eve-system illisible : {e}"))?;
    // Schéma : absent ou 1 accepté ; tout autre rejeté proprement
    // (l'erreur remonte en system_error, jamais de lecture
    // silencieuse d'un format inconnu).
    match raw.schema {
        None | Some(1) => {}
        Some(v) => {
            return Err(format!(
                "eve-system : schéma {v} non pris en charge (attendu 1)"
            ));
        }
    }
    let per_core_pct: Vec<Option<f64>> =
        raw.cpu.per_core_pct.iter().map(|v| clean_pct(*v)).collect();
    let cores = if raw.cpu.cores > 0 {
        raw.cpu.cores
    } else {
        per_core_pct.len()
    };
    Ok(EveSystem {
        schema: raw.schema,
        generated_at: raw.generated_at.as_deref().and_then(parse_ts),
        host: EveHost {
            hostname: raw.host.hostname,
            os: raw.host.os,
            uptime_s: raw.host.uptime_s,
            processes: raw.host.processes,
        },
        cpu: EveCpu {
            cores,
            global_pct: clean_pct(raw.cpu.global_pct),
            per_core_pct,
            load1: clean_pct(raw.cpu.load1),
            load5: clean_pct(raw.cpu.load5),
            load15: clean_pct(raw.cpu.load15),
        },
        memory: EveMemory {
            total_kb: raw.memory.total_kb,
            available_kb: raw.memory.available_kb,
            used_kb: raw.memory.used_kb,
            swap_total_kb: raw.memory.swap_total_kb,
            swap_free_kb: raw.memory.swap_free_kb,
            mem_total_kb: raw.memory.mem_total_kb,
            balloon_kb: raw.memory.balloon_kb,
            mem_available_kb: raw.memory.mem_available_kb,
            mem_used_effective_pct: clean_pct(raw.memory.mem_used_effective_pct),
            swap_used_pct: clean_pct(raw.memory.swap_used_pct),
            zswapped_kb: raw.memory.zswapped_kb,
            zswap_kb: raw.memory.zswap_kb,
            psi_memory_some_avg60: clean_pct(raw.memory.psi_memory_some_avg60),
            psi_cpu_some_avg60: clean_pct(raw.memory.psi_cpu_some_avg60),
            total_effective_kb: raw.memory.total_effective_kb,
            used_effective_kb: raw.memory.used_effective_kb,
            ram_pressure_alert: raw.memory.ram_pressure_alert,
        },
        disks: raw
            .disks
            .into_iter()
            .map(|d| EveDisk {
                mount: d.mount,
                total_bytes: d.total_bytes,
                used_bytes: d.used_bytes,
                free_bytes: d.free_bytes,
            })
            .collect(),
        gpu: raw.gpu.map(|g| EveGpu {
            name: g.name,
            usage_pct: clean_pct(g.usage_pct),
            vram_used_mb: g.vram_used_mb,
            vram_total_mb: g.vram_total_mb,
            temp_c: clean_pct(g.temp_c),
        }),
    })
}
