# План разработки `agy-adwaita` (Rust + GTK4 / Libadwaita)

Цель — создать быстрое, нативное Linux-приложение на **Rust + GTK4/Libadwaita** для **Google Antigravity (`agy acp`)** с опытом использования уровня **OpenCode GUI** и **Claude Desktop**: мгновенный запуск, плавный стриминг на 120 Гц, чистый Markdown и блоки кода, аккуратные карточки мыслей и вызовов инструментов, inline-диффы, интерактивные апрувы, проекты/сессии/форки и встроенная инспектор-панель.

---

## Обзор вех (Milestones)

| Веха | Фокус | Результат |
|---|---|---|
| **M0** | Фундамент и ACP-ядро (`crates/agy-acp`) | Работающий асинхронный Rust ACP-клиент к `agy acp --stdio`, детерминированный mock-сервер, unit/integration-тесты и CLI smoke-тест |
| **M1** | MVP Libadwaita чат (`crates/agy-adwaita`) | Открывается окно `adw::ApplicationWindow`, можно создать сессию, отправить промпт и видеть стриминг ответа и мыслей |
| **M2** | UX уровня Claude Desktop / OpenCode | Нативный рендеринг Markdown (`pulldown-cmark`) + `sourceview5` код-блоки, карточки `tool_call`, план (`plan`), интерактивные пермишены (`request_permission`) |
| **M3** | Проекты, сессии и мультимодальность | Сайдбар воркспейсов, `session/list` / `load` / `resume` / `fork`, `@`-автодополнение файлов (fuzzy), вставка скриншотов (`image`), `configOptions` (модель/режим) |
| **M4** | Инспектор-панель и Power-фичи | Правая панель (`adw::OverlaySplitView`): Git/Tool Diff Viewer, контекст-файлы, встроенный `vte4`-терминал, Command Palette (`Ctrl+K`), профили других ACP-агентов (`opencode acp`) |
| **M5** | Полировка и интеграция в систему | Адаптивность (`adw::Breakpoint`), системные уведомления, `.desktop` + иконка, профилирование скролла на длинных чатах, сборка release-бинарника / RPM / Flatpak |

---

## M0 — Фундамент и ACP-транспорт (`crates/agy-acp`)

**Задачи:**
1. Создать Cargo workspace (`Cargo.toml`) и выделить чистый протокольный крейт `crates/agy-acp` (без зависимостей от GTK, чтобы тесты и отладка протокола компилировались мгновенно).
2. Реализовать модули `crates/agy-acp/src/`:
   - `error.rs`: типизированные ошибки `AcpError` (`thiserror`) для I/O, JSON-RPC error responses, таймаутов, закрытого канала и сбоев процесса.
   - `process.rs`: `ProcessSupervisor` и `AgyLaunchConfig` — спавн `agy acp --stdio` (поддержка `--sandbox`, `--process-per-session`, `--add-dir`, `--log-file`, `PR_SET_PDEATHSIG` через `libc::prctl`, чистый shutdown `stdin drop` → `SIGTERM` → `SIGKILL`, перехват `stderr` в кольцевой буфер).
   - `rpc.rs`: строгий двусторонний NDJSON JSON-RPC 2.0 мультиплексор поверх `tokio::io::{AsyncBufRead, AsyncWrite}` (корреляция `id` через `oneshot`, обработка входящих запросов `Agent → Client`, входящих уведомлений, таймауты, отмена, опциональный wire-логгер `--debug-acp` с маскированием секретов).
   - `protocol.rs`: `serde`-модели для ACP v1 (`initialize`, `authenticate`, `session/new`, `session/list`, `session/load`, `session/resume`, `session/fork`, `session/close`, `session/prompt`, `session/cancel`, `session/update`, `session/request_permission`, `session/set_mode`, `session/set_config_option`) с поддержкой `camelCase`/`snake_case` алиасов.
   - `client.rs`: высокоуровневый `AcpClient` с потоком событий (`tokio::sync::broadcast` / `mpsc`) и регистрируемым обработчиком входящих запросов агента (`request_permission`, опционально `fs/*`).
3. Реализовать детерминированный `mock_acp_server` (shared async server + `examples/mock_acp_server.rs`) и набор unit/integration-тестов без расхода квот Google.
4. Добавить `examples/smoke.rs` для проверки живого цикла `initialize` → `session/new` → `session/prompt` → стриминг `session/update` → `session/cancel` с реальным `agy acp`.

**Критерий готовности (DoD):**
- `cargo test -p agy-acp` и `cargo clippy` проходят чисто;
- Mock-тесты покрывают handshake, стриминг мыслей/текста/тулзов/плана, двусторонний `session/request_permission`, `session/cancel`, ошибки JSON-RPC и остановку процесса;
- Smoke-пример умеет отработать полный цикл против живого `agy acp --stdio`.

---

## M1 — MVP Libadwaita-приложения (`crates/agy-adwaita`)

**Задачи:**
1. Подключить `gtk4`, `libadwaita`, `async-channel`, `tokio` (фоновый multi-threaded `Runtime`, доставка событий в `glib::MainContext` через `glib::spawn_future_local`).
2. Собрать каркас главного окна (`ui/window.rs`):
   - `adw::NavigationSplitView` (левая колонка сессий + правая область чата);
   - `adw::ToolbarView` с `adw::HeaderBar` (заголовок сессии, переключатель сайдбара, кнопка «Новый чат»);
   - Стартовый экран `EmptyState` (как в Claude Desktop: приветствие, выбор рабочей папки, быстрые подсказки).
3. Собрать базовую ленту сообщений (`ui/chat_view.rs`):
   - `gtk::ScrolledWindow` + `adw::Clamp` (макс. ширина ~820px);
   - Умный авто-скролл: липнет к низу при стриминге, мгновенно отпускает, если пользователь прокрутил вверх (+ плавающая кнопка «↓ Вниз»).
4. Собрать базовый композер (`ui/composer.rs`):
   - Закруглённая Libadwaita-карточка (`card`), многострочный `gtk::TextView` с авто-ростом до ~8 строк;
   - Отправка по `Enter` (перенос по `Shift+Enter`, настраиваемо), кнопка **Stop** (`session/cancel`) во время генерации.
5. Подключить реальный `AcpClient` (и опциональный профиль `mock_acp_server` для оффлайн-разработки UI): отображение стриминга текста и простого блока мыслей.

**Критерий готовности (DoD):**
- Приложение запускается бинарником `agy-adwaita`, создаёт сессию в выбранной директории, плавно стримит ответ без фризов UI и позволяет прервать генерацию.

---

## M2 — UX уровня OpenCode GUI и Claude Desktop

**Задачи:**
1. **Инкрементальный Markdown-рендерер (`ui/markdown.rs`)**:
   - Нативный zero-copy парсинг через `pulldown-cmark` в GTK4-виджеты (никакого WebView);
   - Заголовки, списки, цитаты, таблицы, кликабельные ссылки (`file://` для открытия в редакторе/инспекторе);
   - Блоки кода на `sourceview5::View` (авто-определение языка, адаптация схемы подсветки под Light/Dark, заголовок с языком и кнопкой «Копировать» + `adw::Toast`);
   - Батчинг перерисовки при стриминге (~30–50 мс) + обновление только последнего незавершённого блока.
2. **Блоки рассуждений (`ui/thought_block.rs`)**:
   - Компактная сворачиваемая карточка в стиле Claude Desktop: анимированный статус «Думает…» во время генерации → «Думал 3.8с» после завершения.
3. **Карточки вызовов инструментов (`ui/tool_card.rs`)**:
   - Группировка последовательных шагов («Прочитано 4 файла, выполнен поиск…»);
   - Специализированный вид по `kind` (`read`, `edit`, `execute`, `search`, `delete`): статус-иконка, путь к файлу, компактный inline-diff для правок, сворачиваемый stdout/stderr для команд.
4. **План агента (`ui/plan_widget.rs`)**:
   - Отображение `sessionUpdate: "plan"` как чек-листа шагов (`pending` / `in_progress` / `completed`).
5. **Интерактивные подтверждения (`session/request_permission`)**:
   - Inline action-bar прямо в ленте чата с кнопками из `options` агента (`Allow Once`, `Allow Always`, `Reject`) + предпросмотр команды/диффа;
   - Бейдж «Ждёт подтверждения» на сессии в сайдбаре и desktop-уведомление, если окно не в фокусе.

---

## M3 — Проекты, история сессий и мультимодальность

**Задачи:**
1. **Управление проектами и воркспейсами (`state/workspaces.rs`)**:
   - Добавление папок проектов через `gtk::FileDialog`, сохранение состояния в `~/.config/agy-adwaita/workspaces.json`;
   - Группировка сессий по проектам в сайдбаре (с веткой Git и живыми статусами).
2. **Полный жизненный цикл сессий по ACP**:
   - История через `session/list` и `session/load` / `session/resume`;
   - Ветвление диалога через `session/fork`;
   - Закрытие/удаление сессий (`session/close`), переименование и закрепление;
   - Поддержка `additionalDirectories`.
3. **Умный композер**:
   - Автодополнение `@путь/к/файлу` (нативный fuzzy-поиск на `ignore` + `nucleo-matcher` в фоновом потоке) → `embeddedContext`;
   - Автодополнение `/` slash-команд (`available_commands_update`);
   - Вставка изображений через `Ctrl+V`, Drag-and-Drop и кнопку скрепки → `promptCapabilities.image`.
4. **Переключатели модели, режима, песочницы и прокси**:
   - Динамические `configOptions` / `modes` в `gtk::DropDown` в нижней панели композера;
   - Индикатор `--sandbox` и индикатор активного прокси (`Proxy: socks5://***@host:port` с маскированием пароля);
   - Выбор режима прокси (`AgyPool` из `~/.antigravity_tools/gui_config.json` с выбором узла из пула / `Manual` / `System` / `Direct`) и параметров запуска в `adw::PreferencesDialog`.
5. **Авторизация и статус аккаунта**:
   - Обработка `authMethods` / диалог входа и диагностическая панель логов ACP.

---

## M4 — Инспектор-панель и Power-фичи

**Задачи:**
1. **Правая выдвижная панель (`adw::OverlaySplitView`)**:
   - **Changes (Diff)**: изменённые файлы текущей сессии / `git status` + diff через `sourceview5::View` + действия «Открыть в редакторе» и revert;
   - **Plan & Context**: активный план, рабочие директории, MCP-серверы и метаданные сессии;
   - **Terminal**: лениво создаваемый нативный `vte4::Terminal` в `cwd` проекта.
2. **Command Palette (`Ctrl+K`)**:
   - Нативный `adw::Dialog` с быстрым fuzzy-поиском по проектам, сессиям и действиям.
3. **Профили ACP-бэкендов**:
   - По умолчанию `agy acp --stdio --process-per-session --sandbox`;
   - Подключение `opencode acp` и кастомных ACP-серверов с авто-адаптацией UI под `agentCapabilities`.

---

## M5 — Полировка, производительность и поставка

**Задачи:**
1. **Производительность на длинных сессиях**:
   - Профилирование RAM и FPS на 200+ сообщениях; при необходимости перевод длинных списков на `gtk::ListView`.
2. **Адаптивность и GNOME HIG**:
   - `adw::Breakpoint` для узких окон, `gtk::ShortcutsWindow` (`Ctrl+?`), `gio::Notification`.
3. **Упаковка и интеграция в Linux-десктоп**:
   - `.desktop`-файл, SVG-иконка (включая symbolic), AppStream metadata, релизный профиль (`lto = "thin"`, `strip = true`), опционально RPM spec / Flatpak.

---

## Ключевые риски и как их закрываем

| Риск | Митигация |
|---|---|
| Расхождения диалекта `agy acp` со спецификацией ACP (`camelCase` vs `snake_case`, доп. поля `_meta`) | Wire-логгер в `--debug-acp` + `#[serde(alias = "...")]` и сохранение неизвестных полей через `extra: Map<String, Value>`. |
| Перерисовка длинного Markdown при стриминге | Батчинг каждые ~35–45 мс + инкрементальное обновление только последнего блока; `pulldown-cmark` парсит килобайты за микросекунды. |
| Разделение потоков `tokio` и GTK4 (`!Send` виджеты) | Весь ACP/I/O/git/fuzzy живёт на `tokio::Runtime`, в UI передаются типизированные `AppEvent` через `async-channel`, потребляемые в `glib::spawn_future_local`. |
| Висящие дочерние процессы `agy acp` при крэше GUI | `unsafe { pre_exec }` с `libc::prctl(PR_SET_PDEATHSIG, SIGTERM)` на Linux + гарантированный graceful shutdown в `Drop`/exit. |
| Медленная пересборка GTK4-крейтов в Rust | Разделение workspace на `agy-acp` (без GTK) и `agy-adwaita` + опциональный линкер `mold`. |
