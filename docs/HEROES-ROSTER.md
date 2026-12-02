# Ростер lightcraft-ir (Rust-форк LightCraft) (Pillars of Eternity · Harness²)

> **Управляется централизованно:** `~/Documents/ir-profiles-hub/agent-ops/` (`pantheon.json` + `sync_agents.py`).  
> **Иерархия:** Боги Эоры — координаторы процессов (`mode`); Персонажи — агенты-исполнители (`c5`).

## Координаторы (Боги Эоры · `mode`)

| Бог | Титул | Вызов | Роль |
|---|---|---|---|
| **Скейн** (`skaen`) | Бог тайного форка, бунта и скрытого клинка | `/skaen` | Координатор Rust-форка lightcraft-ir: развитие ИК-функционала внутри апстрима storytold/lightcraft по IR-FORK.md и craft-house-rules. |

## Агенты-исполнители (Персонажи · `c5`)

| Персонаж | Модель | Вызов | Специализация |
|---|---|---|---|
| **Видмонд** (`wymund`) | `gemini-4-neon-high` | `/wymund` | Жрец Скейна · Rust-инженер форка lightcraft-ir: crates/pipeline (ir_mix_catalog.rs), crates/ui-egui (ir_tab.rs), crates/nikon-he, сборки .app. |
| **Серафен** (`serafen`) | `gpt-6.2-sol` | `/serafen` | Страж форка и CI (IR-FORK.md + craft-house-rules): минимальность diff к апстриму, запрещённые файлы, cargo xtask ci --quick, ir_hub.py check. |
