# Архитектура `agy-adwaita` (Rust + GTK4 / Libadwaita)

## 1. Высокоуровневая схема

Приложение строится как Cargo workspace с жёстким разделением на независимый протокольный крейт (`agy-acp`) и UI-крейт (`agy-adwaita`). UI никогда не парсит JSON-RPC напрямую и не знает деталей запуска конкретного CLI-агента.

```mermaid
flowchart LR
    subgraph UI["crates/agy-adwaita — GTK4 / Libadwaita (Main Thread)"]
        Win["MainWindow<br/>(adw::NavigationSplitView)"]
        Chat["ChatView + pulldown-cmark<br/>+ sourceview5 + ToolCards"]
        Comp["Composer<br/>(@files, images, modes)"]
        Insp["Inspector<br/>(Diff, Plan, vte4)"]
        Perm["Inline Permission Card"]
    end

    subgraph Bridge["Event Bridge"]
        Chan["async-channel<br/>UiCommand ↔ AcpEvent"]
    end

    subgraph State["Application State & Persistence"]
        WS["WorkspaceManager"]
        SM["SessionStore"]
        CFG["Settings & Agent Profiles"]
    end

    subgraph ACP["crates/agy-acp — Pure Async Rust (Tokio Runtime)"]
        Client["AcpClient<br/>(lifecycle & handlers)"]
        RPC["JsonRpcTransport<br/>(NDJSON stdin/stdout)"]
        Proc["ProcessSupervisor<br/>(PR_SET_PDEATHSIG)"]
    end

    subgraph Backend["External ACP Agent Process"]
        Agy["agy acp --stdio<br/>(--sandbox, --process-per-session)"]
        Other["opencode acp / custom ACP"]
    end

    UI <--> State
    State <--> Chan
    Chan <--> Client
    Client <--> RPC
    RPC <--> Proc
    Proc <--> Agy
    Proc -. optional profile .-> Other
```

---

## 2. Интеграция `tokio` и GTK4 (`glib::MainContext`)

GTK-виджеты в `gtk4-rs` являются `!Send` и должны изменяться исключительно в главном потоке `glib::MainContext`:

- **Фоновый `tokio::runtime::Runtime`** (multi-thread): обслуживает `AcpClient`, чтение/запись `stdin`/`stdout` дочернего процесса, перехват `stderr`, `git diff`, индексацию файлов (`ignore`/`nucleo-matcher`) и кодирование изображений в base64.
- **Главный поток `glib::MainContext`**: исполняет виджеты GTK4/Libadwaita и потребляет поток событий через `glib::spawn_future_local` + `async-channel::Receiver<AppEvent>`.
- **Батчинг стриминга**: поступающие `agent_message_chunk` / `agent_thought_chunk` аккумулируются в буфере и сбрасываются в виджеты не чаще раза в ~35–45 мс (`glib::timeout_add_local`), гарантируя стабильные 60–120 FPS даже на очень быстром стриминге.
- **Никаких блокировок в UI-потоке**: отправка команд в `AcpClient` идёт через неблокирующий `tokio::sync::mpsc` / `runtime.spawn(...)`.

---

## 3. Модель процессов `agy acp`

### Вариант запуска по умолчанию
Один долгоживущий менеджер-процесс на профиль бэкенда:
```bash
agy acp --stdio --process-per-session --sandbox --log-file ~/.cache/agy-adwaita/agy-acp.log
```

Почему именно так:
- `--process-per-session` (поддерживается в `agy acp` v1.5.26) изолирует воркеры разных сессий на стороне Antigravity, при этом GUI держит одно чистое JSON-RPC соединение.
- `--sandbox` включает встроенную терминальную песочницу по умолчанию (переключаемо в настройках проекта/профиля).
- `--log-file` направляет внутренние логи `agy acp` в предсказуемое место, не засоряя `stdout` (где идёт JSON-RPC) и не падая в read-only окружениях.

### Защита от зомби-процессов
- На Linux дочерний процесс запускается через `tokio::process::Command` с `pre_exec`, вызывающим `libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM)`: даже при аварийном падении GUI (`SIGKILL`) ядро автоматически пошлёт `SIGTERM` процессу `agy acp`.
- При штатном выходе: закрытие `stdin` → ожидание завершения до 3 сек → `SIGTERM` → ожидание до 1 сек → `SIGKILL`.
- `stderr` дочернего процесса постоянно дренируется отдельной tokio-задачей в кольцевой буфер фиксированного размера (для диагностической панели «ACP Diagnostics»), чтобы дочерний процесс никогда не завис на полном pipe-буфере.

---

## 4. Ответственность слоёв

### 4.1. `crates/agy-acp` — Протокольный слой (без GTK)
- **`error.rs`**: `AcpError` (`Io`, `Json`, `Rpc`, `TransportClosed`, `Timeout`, `ProcessExited`, `Protocol`, `Proxy`).
- **`proxy.rs`**:
  - Нативное проксирование на уровне ядра, совместимое с `agy-proxied` (без зависимости от bash/`jq`):
    - Режимы `ProxyMode`: `System` (наследовать окружение), `Direct` (явно очистить `*_PROXY`), `AgyPool` (`AGY_PROXY_URL` → `PROXY_URL` → `~/.antigravity_tools/gui_config.json` `.proxy.proxy_pool.proxies` с fail-fast, чтобы трафик случайно не ушёл в обход прокси), `Manual { url }`.
    - Инъекция `HTTP_PROXY`/`HTTPS_PROXY`/`ALL_PROXY` (upper+lower), `NO_PROXY`/`no_proxy` (`127.0.0.1,localhost,::1`), `AGY_CLI_DISABLE_AUTO_UPDATE=true` непосредственно в дочерний процесс.
    - Обязательное маскирование кредов (`scheme://***@host:port`) в `Debug`, логах и UI-индикаторах.
- **`process.rs`**:
  - `AgentCommand` / `AgyLaunchOptions` (бинарник, аргументы, `cwd`, `env`, `env_remove`, `proxy`, `--sandbox`, `--process-per-session`, `--add-dir`, `--log-file`).
  - `ProcessSupervisor`: запуск, `PR_SET_PDEATHSIG`, кольцевой буфер `stderr`, корректный shutdown и отслеживание статуса завершения.
- **`rpc.rs`**:
  - Кодирование/декодирование JSON-RPC 2.0 по строкам (NDJSON) поверх любых `AsyncBufRead + Unpin` и `AsyncWrite + Unpin` (работает и с дочерним процессом, и с `tokio::io::duplex` в тестах).
  - Полноценная **двусторонность**:
    - `Client → Agent` (`request` с корреляцией `oneshot` и таймаутом + `notify`);
    - `Agent → Client` (входящие `request` с возвратом результата/ошибки, например `session/request_permission`, плюс входящие `notification`, например `session/update`).
  - Опциональный wire-логгер (`wire.jsonl`) для отладки протокола с маскированием чувствительных полей (`apiKey`, `token`, `authorization`, и т.п.).
- **`protocol.rs`**:
  - Типизированные `serde`-структуры ACP v1 с поддержкой `camelCase` и `snake_case` алиасов (`loadSession`/`load_session`, `sessionCapabilities`/`session_capabilities`) и сохранением неизвестных расширений (`_meta`, `extra`).
- **`client.rs`**:
  - Высокоуровневый `AcpClient`: `initialize`, `authenticate`, `session_new`, `session_list`, `session_load`, `session_resume`, `session_fork`, `session_close`, `session_prompt`, `session_cancel`, `session_set_mode`, `session_set_config_option`.
  - Адаптация под `agentCapabilities` (удобные геттеры `supports_image()`, `supports_fork()`, `supports_list()`, и т.д.).
  - Поток событий `AcpEvent` (updates, permission requests, lifecycle/exit).

### 4.2. `crates/agy-adwaita/src/state/` — Состояние приложения
- **`workspaces.rs`**: список проектов (`path`, `name`, `additional_dirs`, `preferred_profile`, `sandbox_enabled`) в `~/.config/agy-adwaita/workspaces.json`.
- **`sessions.rs`**:
  - Единая модель `SessionState`: `session_id`, `workspace_path`, `title`, `status`, `parent_session_id`, `timeline: Vec<TimelineItem>`, `plan: Vec<PlanStep>`, `config_options`, `modified_files`.
- **`settings.rs`**: конфиг приложения (`~/.config/agy-adwaita/config.json`): тема, шрифт кода, отправка `Enter` vs `Ctrl+Enter`, профили ACP-агентов.

### 4.3. `crates/agy-adwaita/src/ui/` — GTK4 + Libadwaita слой
- Изоляция Markdown-рендеринга: при стриминге обновляется **только последний блок** `AssistantMessage`, а уже завершённые блоки и `sourceview5::View` не пересоздаются.
- При переключении между сессиями в сайдбаре используется `gtk::Stack` (кэш открытых `ChatView`) — переключение мгновенное, с сохранением позиции скролла даже во время фонового стриминга.

---

## 5. Безопасность и пермишены

1. **По умолчанию включён `--sandbox`** — пользователь явно видит бейдж `Sandbox` в интерфейсе и может переключить режим для конкретного проекта.
2. **Никакого автоматического `--dangerously-skip-permissions` по умолчанию**: все `session/request_permission` запросы отображаются inline с предпросмотром действия и кнопками из `params.options`.
3. **Уважение системных политик `agy`**: приложение работает поверх настроек `~/.gemini/antigravity-cli/settings.json`.
4. **Безопасность рендеринга**: отсутствие WebView в ленте чата полностью исключает XSS/инъекции через HTML/JS, сгенерированный моделью.
