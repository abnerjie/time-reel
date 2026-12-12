//! 智能搜索模块（Phase S1：结构化搜索 + FTS5/LIKE 兜底 + 确定性自然语言解析）
//!
//! 本模块刻意不依赖 `tauri`，可在纯 Rust 环境下独立编译与单测。

pub mod engine;
pub mod fts;
pub mod parser;
pub mod types;

#[cfg(test)]
mod tests;

pub use engine::{
    delete_person_alias, get_search_suggestions, list_person_aliases, list_search_history,
    record_search_history, upsert_person_alias, SearchEngine,
};
pub use fts::{
    delete_photos_from_fts, ensure_fts_populated, ensure_fts_table, fts_table_exists,
    is_fts5_available, sync_photos_fts,
};
pub use parser::{QueryParser, RuleQueryParser, SearchDictionary};
pub use types::*;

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
