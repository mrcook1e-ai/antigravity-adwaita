# Полная карта категорий и модулей AI Desktop-приложения (`agy-adwaita`)

> **Назначение документа:** единый каталог всех категорий и модулей, составляющих полноценное **AI Coding / Agentic Desktop App** на Linux (GTK4 / Libadwaita), сопоставленный с практиками ведущих приложений 2025–2026 гг. и текущим состоянием кодовой базы `agy-adwaita` (**~87k LOC**, **106 встроенных Tabler symbolic-иконок**, **240+ тестов**, **EN / RU / ZH-CN**).
>
> Приоритетный план реализации по фазам вынесен в [ROADMAP.md](ROADMAP.md).

### Зафиксированные архитектурные решения
- **Терминал:** подключаем нативный `vte4` (`vte-2.91-gtk4` уже установлен в системе: `0.84.1`).
- **Универсальный Preview:** подключаем изолированный `webkit6` (`webkitgtk-6.0`, опциональный Cargo feature для вкладки Preview — **лента чата остаётся 100% нативной на GTK4 без WebView**).
- **Компоновка правой рабочей области:** развиваем текущий `adw::OverlaySplitView`, добавляя **Tab Bar (вкладки открытых файлов/артефактов)** и **сохранение позиций сплиттеров (`gtk::Paned`)** (без миграции на `libpanel`).
- **Система иконок (100% покрытие Tabler Icons):** все 106 символических иконок интерфейса взяты из [Tabler Icons](https://github.com/tabler/tabler-icons) (MIT, outline, `stroke-width="2.25"`, сконвертированы в `<path fill="#222222">`, нейминг `agy-*-symbolic.svg`) и встроены прямо в бинарник через `gio::Resource` + `IconTheme::add_resource_path`. Приложение не зависит от системных тем иконок (нет «битых» и разнородных системных глифов), авто-перекраска под Light/Dark/Accent работает нативно, а юнит-тест в `icons.rs` гарантирует 100% покрытие.

### Легенда статусов в текущей кодовой базе
- `✅` — реализовано
- `🟡` — реализовано частично / есть ограничения или заглушки
- `⬜` — отсутствует

### Референсы
| Приложение | Ключевые Desktop-паттерны |
|---|---|
| **Claude Code Desktop / Claude Desktop** | Mission Control сайдбар, Worktree-сессии, Side Chat (`/btw`), вкладки/панели, inline-комментарии в Diff, живой Browser Preview с визуальным фидбеком, библиотека Artifacts с версиями |
| **OpenAI Codex Desktop App** | Среды `Local / Worktree / Cloud`, визуальный Side-by-Side Diff + inline-комментарии, встроенный терминал внутри worktree |
| **Google Antigravity IDE** | Agent Manager (Mission Control), асинхронный **Inbox**, структурированные **Artifacts** (Plans, Walkthroughs, Generative UI), браузерный субагент со скриншотами/записями |
| **Zed Agent Panel (автор ACP)** | Нативная скорость на Rust, открытый ACP, `@file`/`@symbol`, компактизация («New From Summary»), checkpoints/rewind, 1-click Branch Review |
| **OpenCode Desktop / Cursor 3 / Windsurf** | Prompt Queuing & mid-stream Steering, иерархия субагентов, hunk-level Accept/Reject, Rules/Memories, MCP Hub |
| **Conductor / Superset / Opcode / T3 Code** | Оркестрация агентов на Git worktrees, 1-click PR, конструктор субагентов и MCP, аналитика токенов/стоимости |
| **Warp / Goose Desktop / Cherry Studio / Roo Code** | Блоки, Recipes/Workflows, Scheduler (Cron), Prompt Enhancer, трей и фоновый режим, гибкая настройка UI |
| **GNOME Builder / GNOME HIG (Libadwaita)** | `VTE4` PTY-терминал, `GtkSourceView5` редактор, `WebKitGTK6` песочница, порталы, мульти-окна, сохранение состояния |

---

## Общая карта категорий

```mermaid
flowchart TB
    Shell["5. Оболочка окна, HeaderBar, Command Palette, Multi-Window"]
    Left["3. Left Sidebar<br/>Проекты · Inbox · Сессии · Футер"]
    ChatIn["1. Модуль чата: Input<br/>Композер · Контекст · Queue · Режимы"]
    ChatOut["2. Модуль чата: Output<br/>Лента · Инструменты · План · Субагенты"]
    Right["4. Right Sidebar / Workspace<br/>Файлы · Git Review · Терминал · Превью · Контекст"]

    Cross1["6. Расширения: MCP · Skills · Rules · Hooks · Workflows"]
    Cross2["7. Безопасность: Sandbox · Permissions · Secrets"]
    Cross3["8. ОС-интеграция: Tray · Notifications · CLI/Portals"]
    Cross4["9. Наблюдаемость: Квоты · Статистика · ACP Диагностика"]
    Cross5["10. UX-фундамент: Onboarding · Настройки · Perf · i18n"]

    Shell --> Left
    Shell --> ChatOut
    Shell --> Right
    ChatOut --- ChatIn
    Cross1 -.-> Shell
    Cross2 -.-> Shell
    Cross3 -.-> Shell
    Cross4 -.-> Shell
    Cross5 -.-> Shell
```

---

## 1. Модуль чата — Окно Input (Композер и ввод контекста)

Кодовая база: `crates/agy-adwaita/src/ui/composer/` (`mod.rs`, `attachments.rs`, `autocomplete.rs`, `controls.rs`, `git_footer.rs`), `crates/agy-adwaita/src/ui/window/composer_bridge.rs`.

### 1.1. Текстовый редактор ввода
| Фича / подмодуль | Референсы | Статус | Детали / пробелы |
|---|---|---|---|
| Многострочный ввод с авто-ростом и `Enter`/`Ctrl+Enter` | Claude, Cursor, OpenCode | `✅` | `gtk::TextView` 38–176px, `SendKeyPref` |
| Изоляция черновиков и вложений **на каждую сессию** | Claude, Codex, Zed | `✅` | `ComposerDraft` сохраняет текст, вложения и `!`-режим per `session_id` / `start:<cwd>` (Phase 0) |
| История отправленных промптов (`↑`/`↓`) | Warp, Claude Code, Codex | `⬜` | Есть только в правом «Терминале» |
| Свёртка длинных вставок («Pasted snippet chip») | Claude Code, Cursor | `⬜` | Большие вставки растягивают поле ввода |
| Счётчик токенов ввода / размера контекста рядом с полем | Zed, Cursor, OpenCode, Roo Code | `⬜` | В шапке есть usage-pill, но в композере счётчика нет |
| Prompt Enhancer / сохранённые шаблоны (Recipes) | Roo Code, Goose, Warp Drive | `⬜` | Нет библиотеки быстрых шаблонов |

### 1.2. Контекст, вложения и `@`-упоминания
| Фича / подмодуль | Референсы | Статус | Детали / пробелы |
|---|---|---|---|
| `@`-автодополнение с fuzzy-поиском | Zed, Cursor, Claude Code | `✅` | Файлы проекта (`git ls-files`), скиллы, `git-diff`, корневые `AGENTS.md`/`GEMINI.md`/`CLAUDE.md` |
| Расширенные `@`-источники (`@dir/`, `@file:L10-50`, `@symbol`, `@branch`, `@url`, `@mcp:`, `@chat`) | Cursor, Zed, Roo Code | `⬜` | Только файлы, скиллы, `git-diff` и 3 корневых файла правил |
| Вложения файлов и картинок (`FileDialog`, `Ctrl+V`, Drag-and-Drop) | Claude Desktop, OpenCode, Cursor | `✅` | Файлы ≤256 KB, изображения ≤10 MB с превью 28×28 |
| Drag-and-Drop из дерева проекта / Git-панели в композер | Cursor, Zed, Claude Code | `🟡` | Из дерева проекта (`files_panel`) в композер работает (`DragSource` + `DropTarget`); DnD из Git-панели пока отсутствует |
| Быстрый скриншот экрана / области через XDG Desktop Portal | Claude Desktop, ChatGPT Desktop | `⬜` | Нативно для Wayland/GNOME |
| Голосовой ввод (Speech-to-Text) / аудио-вложения | Claude Desktop, Cursor, Cherry Studio | `⬜` | `ContentBlock::Audio` есть в `agy-acp`, в UI не используется |

### 1.3. Команды, скиллы и интерактивные режимы ввода
| Фича / подмодуль | Референсы | Статус | Детали / пробелы |
|---|---|---|---|
| `/` Slash-команды и скиллы | Claude Code, OpenCode, Antigravity | `✅` | ACP-команды, скиллы (асинхронное сканирование в фоне), 12 локальных GUI-команд |
| Workflows / Recipes в `/` меню + превью описания | Goose, Antigravity, Cursor | `⬜` | Воркфлоу не сканируются |
| `!` Локальный shell-режим прямо из композера | Claude Code, Warp | `✅` | Янтарная рамка + кнопка «В контекст» |
| **Prompt Queue и Steering во время стриминга** | Cursor, Claude Code, Codex | `⬜` | Сейчас отправка заблокирована на время генерации |
| **Side Chat (`/btw`, `Ctrl+;`)** | Claude Code Desktop | `⬜` | Побочный вопрос в контексте сессии без загрязнения треда |

### 1.4. Панель управления сессией и Git-футер
| Фича / подмодуль | Референсы | Статус | Детали / пробелы |
|---|---|---|---|
| Динамические селекторы Model / Effort / Mode из ACP | OpenCode, Claude Code, Zed | `✅` | Прогреваются через `DraftSession` до первого хода |
| Git-футер: Local/Worktree, ветки, checkout/create, ahead/behind, dirty pill | Codex, Claude Code, Conductor | `✅` | Реализован в `composer.rs` |
| Оперативные переключатели среды в композере (Sandbox, ACP-профиль, набор MCP) | Claude Code, Codex, Zed | `🟡` | Нет быстрого тоггла Sandbox и выбора профиля/MCP без Preferences |

---

## 2. Модуль чата — Окно Output (Лента диалога, инструменты, агенты)

Кодовая база: `crates/agy-adwaita/src/ui/chat_view/` (`mod.rs`, `updates.rs`, `replay.rs`, `task_card.rs`, `recap.rs`, `swarm_card.rs`, `permission_card.rs`, `clarification_card.rs`, `media_card.rs`, `thought.rs`, `tool_cards.rs`, `timeline_rail.rs`, `subagent_dock.rs`, `subagent_parser.rs`), `transcript.rs`, `ui/preview_pane/viewer/transcript_view.rs`, `ui/markdown/`, `ui/code_block.rs`.

### 2.1. Рендеринг текста, кода и медиа
| Фича / подмодуль | Референсы | Статус | Детали / пробелы |
|---|---|---|---|
| Нативный инкрементальный Markdown + 60 FPS сглаженный стриминг | Zed | `✅` | Заголовки, списки, таблицы, GFM Alerts, сноски, `<details>`, `file://` и `conversation://` |
| Блоки кода (`GtkSourceView5`, 40+ языков, авто-тема, Copy, Open in Pane) | Claude Desktop, OpenCode | `✅` | Инкрементальное обновление без перехвата скролла |
| **Визуальные диаграммы (Mermaid) и математика (LaTeX/KaTeX)** | Claude Desktop, Cherry Studio, Cursor | `✅` | Клик по `mermaid` или `$$...$$` открывает рендер в изолированном `Просмотр` + экспорт SVG/PNG (чат остаётся 100% без WebView) |
| **Медиа от модели**: `ContentBlock::Image`, `Audio`, удалённые `http(s)`-картинки | Claude Desktop, Antigravity, Cherry Studio | `✅` | `media_card.rs`: нативный рендер `Image` (клик → `Просмотр` с зумом и «Сохранить как…») и `Audio` (`gtk::MediaControls`) |
| **Artifact Cards в ленте** (рукопожатие чат ↔ правая панель + версии v1/v2) | Claude Artifacts, Antigravity Artifacts | `🟡` | Объекты и чипы файлов открываются в правой панели, версионирование артефактов работает в `Просмотр` |

### 2.2. Рассуждения, вызовы инструментов и гейты одобрения
| Фича / подмодуль | Референсы | Статус | Детали / пробелы |
|---|---|---|---|
| Блок рассуждений (`ThoughtBlock`) с таймером и авто-сворачиванием | Claude Desktop, OpenCode | `✅` | Нативный GTK4 Markdown (`MarkdownView`) без WebView + сводка текущей мысли в шапке `TaskActivityCard` |
| Встроенная **Task / Activity Card** + чипы файлов + шторка «Подробности» | Antigravity, Claude Code, OpenCode | `✅` | `TaskActivityCard` объединяет мысли, шаги плана и все вызовы инструментов в одну карточку; чипы изменённых файлов (`+N -M`) всегда видны снаружи; хронологический лог инструментов скрыт под «Подробности (N)» |
| **Живой стриминг вывода команд / `ToolCallContent::Terminal`** | Cursor, Windsurf, Warp, Claude Code | `✅` | `media_card.rs`: извлечение реального вывода и кода возврата из `raw_output` / `extra` + скроллируемая область (≤ 260px) с кнопкой «Открыть целиком» |
| **Inline Permission Cards** (`session/request_permission`) | OpenCode, Claude Code | `✅` | `permission_card.rs`: inline-diff со статистикой `+N -M`, хоткеи (`Enter` / `Esc` / `1..9`) с подсказками-клавишами, «Всегда разрешать» с записью в `settings.json` allowlist |
| **Интерактивные вопросы от агента (Clarification / Multi-choice Cards)** | Claude Code, Antigravity | `✅` | `clarification_card.rs`: нативные Libadwaita-карточки single/multi-choice + свой вариант и отправка структурированного ответа |

### 2.3. Планы, Todo, Субагенты и Swarms
| Фича / подмодуль | Референсы | Статус | Детали / пробелы |
|---|---|---|---|
| План / чек-лист (`plan`, `update_steps`, `TodoWrite`) | Claude Code, Antigravity, Cursor | `✅` | Встроен прямо в `TaskActivityCard` + sticky-полоса над композером + правая панель |
| Карточка итогов / Walkthrough | Antigravity, Claude Code Recap | `✅` | `recap.rs`: авто-сводка «Итоги правок» (файлы, `+N -M`, переходы в diff, открытие сводки в `Просмотр`) |
| Субагенты (`SubagentCornerDock`), **Inline Swarm Card**, **Swarm Board** и **Live Transcripts** | Cursor Subagents, Antigravity | `✅` | `swarm_card.rs` + `agent_panel.rs` + `transcript.rs` + `transcript_view.rs`: встроенная карточка роя с этапами из `swarm/plan.json`, живой просмотр `transcript.jsonl` в «Просмотр» с авто-обновлением и быстрые действия (`Лог` / `Чат` / `Написать` / `Статус` / `Стоп`) |

### 2.4. История, Checkpoints, Навигация и Производительность
| Фича / подмодуль | Референсы | Статус | Детали / пробелы |
|---|---|---|---|
| Умный авто-скролл + кнопка «Вниз» + правый `TimelineRail` | Claude, OpenCode | `✅` | Работает стабильно |
| **Checkpoints & Rewind (`/rewind`, `Esc+Esc`)** | Claude Code, Cursor, Zed, Roo Code | `⬜` | Авто-снапшот файлов + чата на каждом ходе и откат |
| **Действия на каждом сообщении**: Edit & Resend, Retry, Fork с хода, Delete, Copy | Claude Desktop, Zed, Cherry Studio | `🟡` | Copy работает и на свежих ходах, и на реплее `session/load` (Phase 0); Edit/Retry/Fork с хода — в Phase 3 |
| **Поиск по текущему чату (`Ctrl+F`)** | Стандарт Desktop App | `⬜` | Отсутствует |
| **Управление контекстом**: `/compact` и «Новый чат из саммари» | Zed, Claude Code, Goose | `🟡` | Есть pill в шапке, нет кнопок действий |
| **Экспорт диалога** (Markdown / HTML / JSON) | Claude Desktop, Cherry Studio, Opcode | `⬜` | Отсутствует |
| **Стартовый экран (Empty State)** с быстрыми контекстными подсказками | Claude Desktop, Codex, Cursor | `🟡` | Есть выбор проекта + композер; нет быстрых промптов |
| **Визуализация и виртуализация длинных сессий** | Zed, GNOME HIG | `🟡` | Пагинация реплея (порционная догрузка ранних ходов с якорем скролла) + LRU-выгрузка неактивных `ChatView` (`MAX_IDLE_CHAT_VIEWS = 6` с `session/close`) + budgeted event loop; видимые сообщения внутри `ChatView` пока в `gtk::Box` |

---

## 3. Модуль проектов и навигации (Left Sidebar)

Кодовая база: `crates/agy-adwaita/src/ui/sidebar/` (`mod.rs`, `project_section.rs`, `session_row.rs`, `inbox.rs`, `footer.rs`).

### 3.1. Верхняя часть (Top)
| Фича / подмодуль | Референсы | Статус | Детали / пробелы |
|---|---|---|---|
| `+ Новый чат` (`Ctrl+N`), сворачивание (`Ctrl+B`), быстрые разделы | Claude Desktop, OpenCode | `✅` | «Лимиты и статистика», «MCP и навыки» |
| **Inbox / Центр внимания (Mission Control)** | Antigravity Inbox, Claude Code Desktop | `✅` | Раздел «Входящие» в левой панели: апрувы → ошибки → готовые фоновые чаты со счётчиком и сбросом |
| **Поиск и фильтрация сессий** (fuzzy, поиск по тексту, фильтры по статусу) | Claude Code, Codex | `🟡` | Сейчас substring-поиск только по заголовку |
| Быстрые разделы: **Библиотека артефактов**, **Автоматизации (Cron)**, **Рецепты** | Claude Desktop, Goose | `⬜` | Отсутствуют |

### 3.2. Центральная часть (Middle)
| Фича / подмодуль | Референсы | Статус | Детали / пробелы |
|---|---|---|---|
| Группировка по проектам + ветка Git + dirty-точка + «Показать ещё» + `Разговоры` | OpenCode, Codex, Claude Code | `✅` | Базовая модель работает |
| Живые статусы (`Spinner`, `Warn`, `Unread`, время) + контекстное меню сессии | OpenCode, Claude Code, Codex | `✅` | Контекстное меню синхронизирует `ctx_close_btn` и `ctx_pin_btn` по `SessionLoaded` (Phase 0) |
| **Иерархия Git Worktrees под проектом** | Codex, Conductor, Superset, Claude Code | `⬜` | Сейчас worktrees добавляются как плоские отдельные проекты |
| **Вложенное дерево `Fork` и `Subagent`-сессий** | `UX_DESIGN.md`, Cursor, Antigravity | `⬜` | Сейчас плоские строки `↳ Role` |
| **Контекстное меню проекта** (открыть в Files/IDE/Terminal, настройки проекта, создать Worktree, порядок DnD) | Conductor, Codex, GNOME Builder | `🟡` | «Открыть в Файлах / Терминале / системе» и удаление из списка работают (`project_section.rs`); проектные настройки и Worktree из меню — в Phase 4 |
| **Счётчик изменений (`+N -M`) и статус PR на карточке сессии** | Codex, Claude Code, Conductor | `⬜` | Отсутствует |
| **Архив сессий** (вместо скрытия с массовым восстановлением) | Claude Desktop, Codex | `🟡` | Только `hidden_sessions` в Preferences |
| Виртуализация списка сессий | GNOME HIG | `⬜` | Создаются виджеты и поповеры для всех 150 сессий сразу |

### 3.3. Нижняя часть (Bottom)
| Фича / подмодуль | Референсы | Статус | Детали / пробелы |
|---|---|---|---|
| `Настройки` (`Ctrl+,`) и статус ACP-соединения | OpenCode, Goose | `✅` | Версия, прокси и capabilities в тултипе |
| **Мини-виджет квот (5h / weekly) и аккаунта** | Claude Desktop, Opcode | `✅` | `sidebar/footer.rs`: аватар/инициалы, статус ACP-соединения, 5h/weekly полоски квот, поповер аккаунта и быстрые переходы в Stats/Preferences/Reconnect |
| **Быстрый переключатель Профиля ACP / Прокси / Песочницы** | Cherry Studio, OpenCode | `⬜` | Только через `PreferencesDialog` |
| **Кнопка диагностики / логов ACP** | Opcode, Goose | `⬜` | Нет быстрого доступа к `stderr` и `wire.jsonl` |

---

## 4. Модуль обзора проекта и рабочей области (Right Sidebar / Workspace)

Кодовая база: `crates/agy-adwaita/src/ui/preview_pane/` (`mod.rs`, `layout.rs`, `shell.rs`, `tab_bar.rs`, `tabs.rs`, `objects.rs`, `agent_panel.rs`, `modules_menu.rs`, `file_tree.rs`, `files_panel/`, `git_panel/`, `terminal/`, `viewer/`).

### 4.1. Оболочка и управление панелями
| Фича / подмодуль | Референсы | Статус | Детали / пробелы |
|---|---|---|---|
| Модульный стек + Workspace-режим + ресайз ширины (280–880px) | VS Code, OpenCode | `✅` | Workspace (свитчер + нижний терминал) и Stacked, порядок/скрытие/ширина сохраняются |
| **Вкладки (Tab Bar) открытых файлов/артефактов** внутри `Просмотр` | Claude Code, Cursor, Zed, GNOME Builder | `✅` | `adw::TabBar` + `TabView`, `Ctrl+W`, drag-reorder, маркер `•`, подтверждение закрытия dirty |
| **Сохранение вертикальных позиций сплиттеров (`gtk::Paned`)** | VS Code, GNOME Builder | `✅` | Сохраняются в `config.json` для `Stacked` и шторки `Терминал` (Phase 1) |

### 4.2. Файлы проекта (Project File Explorer)
| Фича / подмодуль | Референсы | Статус | Детали / пробелы |
|---|---|---|---|
| **Дерево директорий проекта** (`gtk::TreeListModel` + `ListView`, `.gitignore`, тоггл скрытых, `additionalDirectories`) | Cursor, Zed, Claude Code, GNOME Builder | `✅` | `ui/preview_pane/files_panel/` + `file_tree.rs` (Phase 1) |
| **Живой File Watcher** (`gio::FileMonitor`) и **Git-декорации** (`M`/`A`/`U`/`D`) | VS Code, Zed, Cursor | `✅` | Дебаунс 260мс, проброс бейджей на родительские папки, без сброса раскрытых веток |
| **Действия**: открыть во вкладке, **«В контекст `@`» в 1 клик**, Drag-and-Drop в чат, CRUD файлов, копировать путь | Cursor, Zed, Claude Code | `✅` | Быстрый фильтр, `Ctrl+P`, кнопка `@`, DnD в композер, создание/переименование/корзина |
| **Полнотекстовый поиск по проекту** (`ripgrep`-стиль) | VS Code, Zed, Cursor | `⬜` | Поиск по коду с переходом к строке |

### 4.3. Git-изменения и Code Review
| Фича / подмодуль | Референсы | Статус | Детали / пробелы |
|---|---|---|---|
| `git status`, Stage/Unstage, Revert/Delete, Attach diff, Unified diff | OpenCode, Codex | `✅` | Базовый цикл работает |
| **Side-by-Side Diff** (Unified ↔ Split) | Codex, OpenCode, Cursor, Zed | `✅` | `viewer/diff_view.rs`: синхронизированный скролл, фильтр строк (Phase 2) |
| **Inline-комментирование строк в Diff → отправка замечаний агенту** | Claude Code Desktop, Codex App | `✅` | Встроенные карточки замечаний + кнопка «Отправить N замечаний агенту» |
| **Hunk-level Accept / Reject / Stage** | Cursor, Zed, OpenCode | `✅` | Stage / Unstage / Revert каждого хунка через `git apply` |
| **Commit UI** (+ авто-генерация сообщения агентом), **Amend, Push, Pull, Fetch, Stash** | Cursor, Conductor, Zed | `✅` | `git_panel/`: Commit/Amend, Fetch/Pull/Push, Stash Push/Pop/Apply/Drop |
| **Git Log, Branch Diff («Review Branch») и PR-воркфлоу (`gh`/`glab`)** | Zed, Conductor, Codex | `✅` | Вкладка «История», просмотр коммитов, diff ветки к базовой, ревью агентом, `gh`/`glab` |
| Переключатель скоупа: «Правки этой сессии» vs «Весь `git status`» | Claude Code, Codex | `✅` | Фильтр по файлам, изменённым в текущем чате |

### 4.4. Терминал и процессы (Terminal & Runners)
| Фича / подмодуль | Референсы | Статус | Детали / пробелы |
|---|---|---|---|
| **Настоящий PTY-терминал (`vte4`)**: `$SHELL`, постоянный `cd`/env, ANSI/TrueColor, TUI, `Ctrl+C`, поиск, кликабельные пути | VS Code, Zed, Claude Code, Codex | `✅` | `ui/preview_pane/terminal/` на `vte4 0.10`: Adwaita Light/Dark палитра, OSC 7/8, `file:line` → редактор (Phase 1) |
| **Вкладки терминала + терминал в выбранном Git Worktree** | Codex, Conductor, Warp | `✅` | `adw::TabBar`/`TabView` (`+`), меню выбора worktree при >1 worktree |
| Мост **Terminal → Chat** («Отправить выделение / ошибку в контекст») | Warp, Cursor, Claude Code | `✅` | Отправка выделения и последних 40 строк буфера прямо в композер |
| **Менеджер фоновых процессов / Dev-серверов** (порты, логи, Stop/Restart, «Открыть в Web Preview») | Claude Code Desktop, Antigravity | `✅` | `terminal/dev_servers.rs`: вкладка «Серверы» в терминале, скан портов, Preview/Browser/Stop (Phase 2) |

### 4.5. Просмотр и редактирование артефактов / файлов (Universal Viewer)
| Формат / возможность | Референсы | Статус | Детали / пробелы |
|---|---|---|---|
| **Исходный код** (`GtkSourceView5`) с **редактированием** (`Ctrl+S`, Undo/Redo, `Ctrl+F`) | Zed, Claude Code | `✅` | `ui/preview_pane/viewer/`: редактирование, `Ctrl+S`, Undo/Redo, `sv::SearchContext`, dirty-guard (Phase 1) |
| **Markdown** (`.md`, планы, walkthroughs, `SKILL.md`): переключатель **Rendered ↔ Source/Edit** + комментирование плана | Claude Docs, Antigravity | `🟡` | Есть переключатель «Просмотр ↔ Код» с живым перерендером; комментирование плана — в Phase 2 |
| **Web / HTML / Live Localhost Preview (`WebKitGTK6`)**: адресная строка, Reload, viewport, DevTools/Console | Claude Code, OpenCode, Antigravity | `✅` | `viewer/web_preview.rs`: ephemeral `NetworkSession`, Desktop/Tablet/Mobile, Console, DevTools, `/preview` (Phase 2) |
| **Visual Feedback Loop** из Web Preview (скриншот, выбор элемента, console errors → в чат) | Claude Code Desktop, Antigravity | `✅` | «Скриншот → в чат» (`web_view.snapshot` PNG) и «Ошибки консоли → в чат» |
| **SVG**: Zoom/Pan, шахматный фон прозрачности, переключатель **Visual ↔ XML Code** | Claude Artifacts | `✅` | `viewer/media.rs`: Zoom/Pan, 3 фона, живой редактор XML ↔ Visual |
| **Диаграммы (Mermaid / PlantUML / Graphviz)** | Claude Artifacts, Antigravity | `✅` | `viewer/diagrams.rs`: Mermaid + LaTeX/KaTeX с оффлайн-фоллбэком и экспортом SVG/PNG |
| **Изображения**: Zoom/Pan, 1:1, метаданные, сравнение до/после | Claude Desktop, Antigravity | `✅` | Zoom (`+`/`-`/`1:1`/`Fit`, `Ctrl+Scroll`), Pan, 3 фона, метаданные |
| **PDF** (`poppler`), **CSV/TSV** (таблица), **JSON/YAML** (дерево), **Видео/Аудио** (`gtk::Video`) | Antigravity, универсальные клиенты | `✅` | `viewer/{media,structured}.rs`: PDF (`pdfinfo`/`pdftoppm`), CSV/TSV таблица, JSON/YAML дерево, `gtk::Video` |
| **Версионирование и экспорт артефактов** (v1 / v2 / v3, Save As) | Claude Artifacts | `✅` | `viewer/versions.rs`: переключатель `v1`/`v2`/`v3` за сессию + «Сохранить как…» |

### 4.6. Инспектор контекста и агента
| Фича / подмодуль | Референсы | Статус | Детали / пробелы |
|---|---|---|---|
| План / Todo, список субагентов, Объекты сессии | Antigravity, Claude Code | `✅` | Модули «Агент» и «Объекты» |
| **Context Inspector**: загруженные правила, `cwd` + `additionalDirs`, активные MCP-инструменты, разбивка токенов | Zed, Cursor | `⬜` | Запланирован ещё в `PLAN.md` M4 |

---

## 5. Оболочка окна, навигация и мульти-оконность

Кодовая база: `crates/agy-adwaita/src/ui/window/` (`mod.rs`, `acp_events.rs`, `actions.rs`, `chrome.rs`, `composer_bridge.rs`, `events.rs`, `palette_bridge.rs`, `preview_bridge.rs`, `sessions.rs`), `ui/palette.rs`, `main.rs`.

- `✅` `HeaderBar`, usage-pill, breadcrumb субагента, адаптивные `adw::Breakpoint`, `ToastOverlay`, 15 хоткеев + `Ctrl+?`/`F1`.
- `✅` **Восстановление геометрии окна (`width`/`height`/`maximized`) и последней активной сессии** при перезапуске (Phase 0).
- `🟡` **Command Palette (`Ctrl+K`) & Quick Open (`Ctrl+P`)**: ищет команды, проекты, сессии и файлы проекта (`palette.rs` + `fuzzy.rs`); расширить поиском веток, моделей и скиллов.
- `⬜` **Расширенный HeaderBar**: «Открыть в IDE / Терминале / Файлах», «Fork», «Export», кликабельное переименование сессии.
- `⬜` **Мульти-окность (`Ctrl+Shift+N`)**, клавиатурная навигация между панелями (`F6` / `Ctrl+1..4`) и кастомизация хоткеев.

---

## 6. Расширения, Кастомизация и Экосистема агента

Кодовая база: `customizations.rs`, `ui/preferences/` (`mod.rs`, `agent_page.rs`, `extensions_page.rs`, `interface_page.rs`, `network_page.rs`, `system_page.rs`, `helpers.rs`).

- `🟡` **MCP Hub**: есть список, toggle, add/remove — нужны `env`/`headers`, редактирование, живой статус/инструменты/логи и hot-reload.
- `🟡` **Skills & Plugins**: есть поиск, toggle, просмотр `SKILL.md` — нужно создание/редактирование и установка.
- `⬜` **Rules & Memory Manager** (`AGENTS.md`, `GEMINI.md`, `CLAUDE.md`, Memories).
- `⬜` **Hooks & Scheduler (Cron)** UI.
- `🟡` **Профили ACP и конструктор кастомных субагентов** (shell-парсер кавычек для Custom ACP готов в Phase 0; конструктор профилей — в Phase 4).

---

## 7. Безопасность, Пермишены и Песочница

- `✅` `--sandbox` по умолчанию, чтение/запись `settings.json`, нативный прокси (`AgyPool`/`Manual`/`System`/`Direct`) с маскированием кредов.
- `🟡` Конструктор Allowlist/Denylist правил + «Всегда разрешать» из Permission Card; проброс `additionalDirectories` через ACP `session/new`.
- `⬜` Хранение секретов в **GNOME Keyring (`libsecret`)**.

---

## 8. Системная интеграция и фоновая работа (Linux / GNOME)

Кодовая база: `tray.rs`, `data/`.

- `✅` Системный трей (`StatusNotifierItem` + `DBusMenu` + Cairo-кольца квот).
- `🟡` `gio::Notification` — добавить переход в конкретную сессию по клику и опциональные звуки.
- `✅` `.desktop`, `metainfo.xml`, официальные SVG-иконки Google Antigravity + 94 курированные Tabler symbolic-иконки в `gio::Resource`, обработка позиционных аргументов `.desktop %F` / `file://` (Phase 0–3a).
- `⬜` «Сворачивать в трей при закрытии» (фоновая работа агентов), `Adw.AboutDialog`, RPM/Flatpak упаковка, глобальный Quick Launcher.

---

## 9. Наблюдаемость, Аналитика и Надёжность

Кодовая база: `ui/stats_window/` (`mod.rs`, `breakdown_card.rs`, `quotas_card.rs`, `sessions_card.rs`, `helpers.rs`), `crates/agy-acp/src/quota.rs`, `crates/agy-adwaita/src/runtime/` (`mod.rs`, `acp_bridge.rs`, `agent_client.rs`, `git.rs`, `shell.rs`, `workspace_fs.rs`), `logging.rs`.

- `✅` `StatsWindow` (5h/weekly квоты, кэш-хит, токены по сессиям; guard на профиль `Antigravity` в Phase 0; дедупликация перерисовок в Phase 3a).
- `✅` Авто-реконнект ACP (exponential backoff + бесшовный reload активной сессии и сброс stale `is_loaded`/`is_loading`), ротируемый `tracing` логгер (`~/.cache/agy-adwaita/app.log`), детерминированный `AcpClient::flush_events()` при `session/load`.
- `⬜` Расширенная аналитика (графики по дням, разбивка по проектам/моделям, стоимость).
- `⬜` **ACP Diagnostics Console** (живой `stderr`, фильтр `wire.jsonl`, статус воркеров, «Скопировать диагностику»).

---

## 10. UX-фундамент, Настройки и Архитектурное качество

- `✅` 5-страничный searchable `PreferencesDialog` (live-сохранение `show_thinking`/`desktop_notifications` в `settings.json` починено в Phase 0).
- `✅` **Фундамент Phase 0–3a**: модульная декомпозиция (`chat_view/`, `window/`, `preview_pane/`, `runtime/`, `sidebar/`, `composer/`, `markdown/`, `preferences/`, `stats_window/`, `state/`), чистая Git-история, 0 `#[allow(dead_code)]`, 171 unit/интеграционный тест.
- `🟡` Добавить выбор шрифтов/размера, плотность UI, экспорт/импорт настроек.
- `⬜` **First-Run Onboarding Wizard**, локализация (`RU`/`EN`), доступность (a11y), UI/E2E автотесты поверх `mock_acp_server`.
