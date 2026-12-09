# Agy Desktop (`agy-adwaita`)

Нативное Linux-приложение на **Rust + GTK4 + Libadwaita** для работы с Google Antigravity через **Agent Client Protocol (`agy acp`)** — с чистым UX в духе **OpenCode GUI** и **Claude Desktop**, без Electron и без WebView-оверхеда.

## Зачем этот проект

- **Нативный GNOME/Wayland UX**: мгновенный холодный старт (<100 мс), системные темы (Light/Dark/Accent colors), аппаратное ускорение GTK4, минимальное потребление RAM и один нативный бинарник.
- **Ноль лишней обвязки**: вся авторизация Google, квоты, MCP-серверы, скиллы, правила, песочница (`--sandbox`) и хранение сессий работают силами установленного `agy acp`.
- **Мульти-агентный задел**: транспорт строится на стандартном **ACP (JSON-RPC 2.0 over stdio)**, поэтому помимо `agy acp` (основной бэкенд) в профилях можно подключать `opencode acp` и любые другие ACP-совместимые агенты.
- **Проверенные возможности локального `agy acp` (v1.5.26)**:
  - Стриминг ответов, мыслей (`agent_thought_chunk`), вызовов инструментов и планов;
  - Вложения изображений (`image: true`) и встроенный контекст файлов (`embeddedContext: true`);
  - Полноценное управление сессиями по протоколу (`list`, `load`, `resume`, `fork`, `close`, `additionalDirectories`);
  - Изоляция сессий (`--process-per-session`) и песочница (`--sandbox`).

## Стек (Fedora Linux 45)

| Компонент | Технология | Версия на машине / крейт |
|---|---|---|
| Язык и сборка | Rust + Cargo Workspace | `rustc 1.97.1` / `edition = 2024` |
| UI-фреймворк | `gtk4` + `libadwaita` (`gtk4-rs`) | GTK 4.24 / Libadwaita 1.10 |
| Подсветка кода и Diff | `sourceview5` (`GtkSourceView 5`) | `gtksourceview5` 5.22 |
| Встроенный терминал | `vte4` (`VTE4`) | `vte291-gtk4` 0.84 |
| Асинхронность | `tokio` + `glib::MainContext` (`async-channel`) | `tokio` 1.x |
| Markdown и протокол | `pulldown-cmark` + `serde` / `serde_json` | нативный zero-copy парсинг |
| Бэкенд агента | Antigravity CLI ACP Server | `agy` 1.5.26 (`agy acp --stdio`) |

### Системные зависимости (Fedora)

Для сборки GUI-крейта (вехи M1+) нужны `-devel` пакеты:

```bash
sudo dnf install gtk4-devel libadwaita-devel gtksourceview5-devel vte291-gtk4-devel
# Для универсального Web/HTML/Mermaid превью в правой панели (Phase 2+):
sudo dnf install webkitgtk6.0-devel
# Опционально для быстрой инкрементальной линковки:
sudo dnf install mold
```

Крейт `crates/agy-acp` (веха M0) не зависит от GTK и собирается сразу через `cargo test -p agy-acp`.

## Документация проекта

- [docs/DESKTOP_MODULES.md](docs/DESKTOP_MODULES.md) — полная карта категорий и модулей полноценного AI Desktop-приложения с сопоставлением текущего статуса.
- [docs/ROADMAP.md](docs/ROADMAP.md) — приоритетная дорожная карта развития от `v0.1` до `v1.0` (Phase 0–5).
- [PLAN.md](PLAN.md) — исходный план MVP-вех (M0–M5).
- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) — архитектура слоёв, модель процессов, мост `tokio` ↔ `glib::MainContext`, обработка ошибок и пермишенов.
- [docs/UX_DESIGN.md](docs/UX_DESIGN.md) — подробный дизайн интерфейса (OpenCode GUI + Claude Desktop по GNOME HIG / Libadwaita).
- [docs/ACP_PROTOCOL_MAP.md](docs/ACP_PROTOCOL_MAP.md) — карта методов/уведомлений ACP и реальный `initialize`-ответ от `agy acp` v1.5.26.

## Структура репозитория (Cargo Workspace)

```text
agy-adwaita/
├── Cargo.toml
├── README.md
├── PLAN.md
├── docs/
│   ├── ARCHITECTURE.md
│   ├── UX_DESIGN.md
│   └── ACP_PROTOCOL_MAP.md
└── crates/
    ├── agy-acp/                   # M0: чистый async ACP-клиент (tokio + serde, без GTK)
    │   ├── src/
    │   │   ├── error.rs           # Типизированные ошибки (thiserror)
    │   │   ├── protocol.rs        # Типы ACP v1 (camelCase + snake_case алиасы)
    │   │   ├── process.rs         # ProcessSupervisor, PR_SET_PDEATHSIG, stderr-буфер
    │   │   ├── rpc.rs             # Двусторонний NDJSON JSON-RPC 2.0 + wire-логгер
    │   │   └── client.rs          # Высокоуровневый AcpClient + обработчики запросов агента
    │   ├── examples/
    │   │   ├── mock_acp_server.rs # Детерминированный mock ACP-сервер
    │   │   └── smoke.rs           # Живой smoke-тест с `agy acp --stdio`
    │   └── tests/                 # Интеграционные и unit-тесты
    └── agy-adwaita/               # M1+: нативное GTK4 / Libadwaita приложение
        ├── src/
        │   ├── main.rs            # AdwApplication, темы, экшены, хоткеи
        │   ├── state/             # Воркспейсы, сессии, конфиг, профили агентов
        │   └── ui/                # Окно, сайдбар, лента чата, Markdown, композер, инспектор
        └── data/                  # CSS-стили, иконки, .desktop
```
