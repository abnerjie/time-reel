//! 智能搜索模块（Phase S1 + S2.1：结构化搜索 + FTS5/LIKE + Chinese-CLIP RN50 语义索引与混合检索）
//!
//! 本模块刻意不依赖 `tauri`，可在纯 Rust 环境下独立编译与单测。

pub mod encoder;
pub mod engine;
pub mod fts;
pub mod indexer;
pub mod model_store;
pub mod parser;
pub mod types;
pub mod vector_index;

#[cfg(test)]
mod tests;

pub use encoder::{
    BertTokenizer, ChineseClipTractEncoder, SemanticEncoder, CN_CLIP_RN50_DIM,
    CN_CLIP_RN50_MODEL_ID, CN_CLIP_RN50_MODEL_VERSION,
};
pub use engine::{
    delete_person_alias, get_search_suggestions, list_person_aliases, list_search_history,
    record_search_history, upsert_person_alias, SearchEngine,
};
pub use fts::{
    delete_photos_from_fts, ensure_fts_populated, ensure_fts_table, fts_table_exists,
    is_fts5_available, sync_photos_fts,
};
pub use indexer::{
    apply_semantic_settings_patch, load_semantic_settings, run_model_download, run_semantic_index,
    write_setting, SemanticIndexCoordinator, SemanticProgressFn, SemanticSettings,
    DEFAULT_HIGH_SIMILARITY, DEFAULT_LOW_CONFIDENCE_BEST_SIM, DEFAULT_MIN_SIMILARITY,
    DEFAULT_RELATIVE_MARGIN, DEFAULT_SEMANTIC_TOP_K, LOW_CONFIDENCE_FALLBACK_K, MAX_RETRY_COUNT,
    SEMANTIC_TIER_HIGH, SEMANTIC_TIER_MEDIUM, SETTING_AUTO_INDEX_ON_IMPORT,
    SETTING_MIN_SIMILARITY, SETTING_RELATIVE_MARGIN, SETTING_SEMANTIC_ENABLED,
    SETTING_SEMANTIC_TOP_K, STRUCTURED_SOFT_RANK_CAP,
};
pub use model_store::{
    compute_file_blake3, manual_placement_help, resolve_and_verify_models, ModelReadyState,
    ModelResolution, ModelSearchPaths, MODEL_FILES, TEXT_MODEL_FILE, VISION_MODEL_FILE,
};
pub use parser::{QueryParser, RuleQueryParser, SearchDictionary};
pub use types::*;
pub use vector_index::{
    classify_semantic_confidence, clear_model_index, query_semantic_stats, save_index_batch,
    select_semantic_candidates, SemanticSelectionPolicy, SemanticSelectionResult,
    SqliteMemoryVectorIndex, VectorIndex,
};

use sqlx::SqlitePool;

/// 启动时初始化搜索存储：安全检测 FTS5、按需建表并补齐索引。
/// 任意异常只记日志不阻断启动（保障「搜索异常不影响照片管理」硬约束）。
pub async fn init_search_storage(pool: &SqlitePool) {
    match fts::ensure_fts_table(pool).await {
        Ok(true) => match fts::ensure_fts_populated(pool).await {
            Ok(synced) if synced > 0 => {
                tracing::info!("search FTS5 ready, synced {synced} photos");
            }
            Ok(_) => {
                tracing::info!("search FTS5 ready");
            }
            Err(e) => {
                tracing::warn!("初始化填充 photos_fts 失败（不影响照片管理，可降级检索）: {e:#}");
            }
        },
        Ok(false) => {
            tracing::info!("search running in LIKE fallback mode (FTS5 unavailable)");
        }
        Err(e) => {
            tracing::warn!("检测/创建 photos_fts 失败（不影响照片管理）: {e:#}");
        }
    }
}
