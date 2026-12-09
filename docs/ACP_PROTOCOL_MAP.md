# Карта протокола ACP (`agy acp` v1.5.26)

Документ фиксирует реальные возможности установленного на машине сервера `agy acp` и точное соответствие сообщений Agent Client Protocol (JSON-RPC 2.0 over NDJSON `stdio`) элементам интерфейса `agy-adwaita`.

---

## 1. Реальный `initialize` handshake с `agy acp` v1.5.26

Проверено живым запросом к `/home/mrcook1e/.local/bin/agy` (`agy acp --stdio`):

### Запрос клиента (`Client → Agent`)
```json
{
  "jsonrpc": "2.0",
  "id": 1,
  "method": "initialize",
  "params": {
    "protocolVersion": 1,
    "clientCapabilities": {
      "fs": {
        "readTextFile": true,
        "writeTextFile": true
      },
      "terminal": true
    },
    "clientInfo": {
      "name": "agy-adwaita",
      "version": "0.1.0"
    }
  }
}
```

### Фактический ответ `Antigravity ACP Server` v1.5.26 (`Agent → Client`)
```json
{
  "jsonrpc": "2.0",
  "id": 1,
  "result": {
    "protocolVersion": 1,
    "agentInfo": {
      "name": "Antigravity ACP Server",
      "version": "1.5.26"
    },
    "agentCapabilities": {
      "loadSession": true,
      "load_session": true,
      "promptCapabilities": {
        "image": true,
        "audio": false,
        "embeddedContext": true
      },
      "sessionCapabilities": {
        "resume": {},
        "close": {},
        "load": {},
        "list": {},
        "additionalDirectories": {},
        "fork": {}
      },
      "mcpCapabilities": {
        "http": true
      },
      "auth": {
        "logout": {}
      },
      "_meta": {
        "antigravity": {
          "tier": true,
          "systemPrompt": { "append": true },
          "autoReview": true
        }
      }
    },
    "authMethods": [
      { "id": "oauth-personal", "name": "Log in with Google" },
      { "id": "oauth-business", "name": "Log in with Gemini Enterprise" },
      { "id": "gemini-api-key", "name": "Gemini API key" },
      { "id": "agent-platform", "name": "Gemini Enterprise Agent Platform" }
    ]
  }
}
```

### Что это даёт нашему UI из коробки
- **`sessionCapabilities.list / load / resume / close`**: полноценный сайдбар истории без хаков и парсинга базы данных CLI.
- **`sessionCapabilities.fork`**: кнопка ветвления диалога «Fork session» прямо в GUI.
- **`sessionCapabilities.additionalDirectories`**: добавление нескольких папок в контекст одной сессии.
- **`promptCapabilities.image: true`**: прикрепление скриншотов и картинок через Drag-and-Drop / `Ctrl+V`.
- **`promptCapabilities.embeddedContext: true`**: передача файлов и выделенных фрагментов кода через `@file`.
- **`_meta.antigravity`**: поддержка расширений Antigravity (tier, добавление проектных системных инструкций `systemPrompt.append`, `autoReview`).

---

## 2. Маппинг методов `Client → Agent` на действия UI

| Метод ACP | Когда вызывается в UI | Примечания |
|---|---|---|
| `initialize` | Старт процесса `agy acp` | Сохраняем `agentCapabilities`, включаем/выключаем фичи UI |
| `authenticate` | При ошибке неавторизованной сессии или клике «Войти» | Выбор из `authMethods` (по умолчанию `oauth-personal`) |
| `session/list` | Открытие приложения / выбор проекта в сайдбаре | Заполнение списка прошлых диалогов |
| `session/new` | Кнопка «Новый чат» (`Ctrl+N`) | Передаём `cwd` выбранного проекта и `mcpServers` (если нужно) |
| `session/load` / `session/resume` | Клик по сохранённой сессии в сайдбаре | Восстановление истории и продолжение работы |
| `session/fork` | Действие «Ответвить чат» | Создаёт новую дочернюю сессию с текущей историей |
| `session/close` | Закрытие/удаление сессии | Освобождение воркера при `--process-per-session` |
| `session/prompt` | Отправка сообщения из композера | Массив content-блоков (`text`, `image`, `resource` / embeddedContext) |
| `session/cancel` | Кнопка **Stop** или `Esc` во время генерации | Уведомление (notification), мгновенно прерывает генерацию и активные тулзы |
| `session/set_mode` / `session/set_config_option` | Выпадающие списки модели / effort / режима в композере | Динамически строится из `configOptions` / `modes` ответа `session/new` |

---

## 3. Маппинг уведомлений `session/update` (`Agent → Client`) на виджеты

| `update.sessionUpdate` | Виджет в `ChatView` / `Inspector` | Поведение UX |
|---|---|---|
| `agent_thought_chunk` | `ThoughtBlock` (сворачиваемая карточка) | Дописывает текст в текущий блок рассуждений; показывает таймер «Думает…» → авто-сворачивание после появления ответа |
| `agent_message_chunk` | `AssistantMessage` (Markdown-блок) | Батчинг каждые ~40ms → инкрементальное обновление последнего текстового/кодового виджета |
| `tool_call` | `ToolCallCard` (внутри `ToolCallGroup`) | Создаёт карточку с иконкой по `kind` (`read`, `edit`, `execute`, `search`, `delete`), заголовком и спиннером |
| `tool_call_update` | Обновление `ToolCallCard` + вкладка `Changes` | Меняет статус (`in_progress` → `completed` / `failed`), добавляет diff или вывод команды; при правках файлов обновляет счётчик в инспекторе |
| `plan` | `PlanWidget` (в чате и в `Inspector → Plan`) | Обновляет чек-лист шагов (`pending`, `in_progress`, `completed`) |
| `available_commands_update` | Автодополнение `/` в `Composer` | Обновляет список slash-команд в попапе композера |
| `current_mode_update` / `config_option_update` | Нижняя панель `Composer` | Синхронизирует активную модель/режим в выпадающих списках |

---

## 4. Входящие запросы `Agent → Client` (обратные вызовы)

### `session/request_permission`
Агент приостанавливает выполнение и ждёт ответ от клиента:
1. UI вставляет заметную **Permission Card** прямо внизу текущей сессии (акцентная рамка, название инструмента, превью команды/пути/диффа) и рендерит кнопки строго по массиву `params.options` (например: *Allow Once*, *Allow Always*, *Reject*).
2. В сайдбаре на строке этой сессии появляется оранжевый индикатор-бейдж «Требуется подтверждение».
3. Если окно не в фокусе — отправляется `Gio.Notification`.
4. По клику клиент отправляет JSON-RPC response с выбранным `optionId` (или `cancelled`, если пользователь нажал Stop).

### Опциональные клиентские возможности (`fs/*`, `terminal/*`)
- На этапе M0–M2 можно проверять в живых тестах, делегирует ли `agy acp` файловые операции клиенту или выполняет их сам в своём sandbox.
- Если в `clientCapabilities` указывать `fs: false, terminal: false`, агент использует собственные встроенные инструменты и свой `--sandbox` (проще и безопаснее для старта).
- В M4 при необходимости можно поддержать клиентские `fs/*` для синхронизации с несохранёнными буферами или более точного трекинга диффов.

---

## 5. Задел под мульти-бэкенд (Профили агентов)

Так как протокол стандартизирован, в `~/.config/agy-adwaita/config.json` описываются профили:

```json
{
  "default_profile": "antigravity",
  "profiles": {
    "antigravity": {
      "name": "Google Antigravity",
      "command": ["agy", "acp", "--stdio", "--process-per-session", "--sandbox"],
      "icon": "agy-symbolic"
    },
    "opencode": {
      "name": "OpenCode",
      "command": ["opencode", "acp"],
      "icon": "utilities-terminal-symbolic"
    }
  }
}
```

Интерфейс автоматически адаптируется к `agentCapabilities` активного профиля (например, скрывая недоступные кнопки, если какой-то агент не умеет `fork` или `image`).
