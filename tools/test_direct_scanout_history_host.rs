//! Compile the production direct history and shared damage planner together.
#![allow(dead_code)]
#[path = "../userspace/system_apps/gui_server/src/damage_plan.rs"]
mod damage_plan;
#[path = "../userspace/system_apps/gui_server/src/gpu_scanout_damage.rs"]
mod gpu_scanout_damage;
