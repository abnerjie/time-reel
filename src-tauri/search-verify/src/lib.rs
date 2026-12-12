//! Linux 独立验证入口：直接编译并测试真实 crate 中的 `src-tauri/src/models.rs` 与 `src-tauri/src/search/`
//! 不复制业务代码、不依赖 `tauri` / `webkit2gtk`。

#[path = "../../src/models.rs"]
pub mod models;

#[path = "../../src/search/mod.rs"]
pub mod search;

#[cfg(test)]
mod migrate_check {
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

    #[tokio::test]
    async fn sqlx_migrate_runs_0001_through_0006_cleanly() {
        let opts = SqliteConnectOptions::new()
            .filename(":memory:")
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await
            .expect("open memory sqlite");

        sqlx::migrate!("../migrations")
            .run(&pool)
            .await
            .expect("sqlx::migrate! should apply 0001..0006");

        // 再次运行 migrate 保持幂等
        sqlx::migrate!("../migrations")
            .run(&pool)
            .await
            .expect("sqlx::migrate! second run should be idempotent");

        crate::search::init_search_storage(&pool).await;
    }
}
