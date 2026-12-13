use crate::backend::CommandContext;
use crate::workshop_optimizer::{
    cache::{CacheOptions, WorkshopOptimizerCache},
    optimizer::WorkshopOptimizerOpenArgs,
};
use std::sync::Weak;
type WeakShared = Weak<crate::backend::Shared>;

fn weak_shared(ctx: &CommandContext) -> WeakShared {
    std::sync::Arc::downgrade(&ctx.backend().shared)
}
fn fresh_context(shared: WeakShared) -> Option<CommandContext> {
    let backend = crate::Backend {
        shared: shared.upgrade()?,
    };
    backend.begin(None).ok().map(|(ctx, _guard)| ctx)
}

pub fn schedule_startup(ctx: &CommandContext) {
    let shared = weak_shared(ctx);
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(20)).await;
        if let Some(ctx) = fresh_context(shared) {
            run(&ctx, false).await;
        }
    });
}
pub fn schedule_after_launch(ctx: &CommandContext) {
    let shared = weak_shared(ctx);
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        if let Some(ctx) = fresh_context(shared) {
            run(&ctx, false).await;
        }
    });
}
pub fn schedule_identity(ctx: &CommandContext) {
    let shared = weak_shared(ctx);
    tokio::spawn(async move {
        loop {
            let Some(ctx) = fresh_context(shared.clone()) else {
                return;
            };
            if let Some(identity) = read_game_identity(&ctx).await {
                if let Some(event) = ctx
                    .backend()
                    .shared
                    .workshop_optimizer_background
                    .observe_identity(identity)
                {
                    ctx.emit(&event);
                }
            }
            drop(ctx);
            tokio::time::sleep(std::time::Duration::from_secs(600)).await;
        }
    });
}

/// A guarded housekeeping pass. `after_job` bypasses the scheduler/game/staging busy check.
pub async fn run(ctx: &CommandContext, after_job: bool) {
    let scheduler = &ctx.backend().shared.workshop_optimizer_background;
    if !scheduler.try_housekeeping(after_job) {
        return;
    }
    let result = (|| {
        let args: WorkshopOptimizerOpenArgs = scheduler.context()?;
        if args.game != "wh3" {
            return None;
        }
        let game =
            crate::workshop_optimizer::optimizer::path_from_units(&args.game_folder_units).ok()?;
        if !game.is_dir() {
            return None;
        }
        let cache_root = match args.cache_root_units.as_deref() {
            Some(units) => crate::workshop_optimizer::optimizer::path_from_units(units).ok()?,
            None => game.join("whmm_optimized_mods"),
        };
        if !cache_root.is_dir() {
            return None;
        }
        let cache = WorkshopOptimizerCache::new(CacheOptions::new(&cache_root));
        Some(cache.housekeep_default())
    })();
    if let Some(result) = result {
        if let Some(message) = crate::workshop_optimizer::cache::format_housekeeping_line(&result) {
            let event = super::log_format::OptimizerLog::info(message);
            ctx.emit(&event);
        }
    }
    scheduler.end_housekeeping();
}

pub async fn read_game_identity(ctx: &CommandContext) -> Option<String> {
    let args = ctx
        .backend()
        .shared
        .workshop_optimizer_background
        .context()?;
    if args.data_folder_units.is_empty() {
        return Some(String::new());
    }
    crate::workshop_optimizer::optimizer::workshop_optimizer_game_identity(
        ctx.clone(),
        crate::workshop_optimizer::optimizer::WorkshopOptimizerGameIdentityArgs {
            data_folder_units: args.data_folder_units,
            pack_names: args.vanilla_pack_names,
        },
    )
    .await
    .ok()
}
