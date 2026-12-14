<h1>
  <img src="assets/brand/header.svg" alt="Agy Desktop — нативный GTK4 / Libadwaita ACP-клиент" width="100%">
</h1>

<p><a href="README.md">English</a> · <strong>Русский</strong></p>

<p>Нативное Linux-приложение на <strong>Rust, GTK4 и Libadwaita</strong> для работы с <strong>Google Antigravity (<code>agy acp</code>)</strong>, OpenCode и любыми ACP-совместимыми ИИ-агентами.<br>Без Electron и без WebView в ленте чата. Спроектировано для GNOME и Wayland.</p>

<p>
  <a href="https://github.com/mrcook1e-ai/antigravity-adwaita/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/mrcook1e-ai/antigravity-adwaita/ci.yml?style=flat-square&amp;label=CI" alt="Статус CI"></a>
  <a href="https://github.com/mrcook1e-ai/antigravity-adwaita/releases"><img src="https://img.shields.io/badge/Packages-RPM_%7C_DEB_%7C_Arch-050505?style=flat-square&amp;labelColor=2A2A2A" alt="Пакеты RPM, DEB и Arch"></a>
  <a href="docs/ARCHITECTURE.md"><img src="https://img.shields.io/badge/UI-GTK4_%2B_Libadwaita-050505?style=flat-square&amp;labelColor=2A2A2A" alt="GTK4 и Libadwaita"></a>
  <a href="crates/agy-adwaita/data/i18n"><img src="https://img.shields.io/badge/i18n-EN_%7C_RU_%7C_ZH--CN-050505?style=flat-square&amp;labelColor=2A2A2A" alt="Языки: EN, RU, ZH-CN"></a>
  <a href="LICENSE-MIT"><img src="https://img.shields.io/badge/license-MIT_OR_Apache--2.0-050505?style=flat-square&amp;labelColor=2A2A2A" alt="Лицензия: MIT OR Apache-2.0"></a>
</p>

<p>
  <a href="docs/README.md"><strong>Документация</strong></a> ·
  <a href="INSTALL.md">Сборка и установка</a> ·
  <a href="AGENTS.md">Гайд для LLM / мейнтейнеров</a> ·
  <a href="CONTRIBUTING.ru.md">Участие в разработке</a>
</p>

---

## Интерфейс

<p align="center">
  <img src="assets/screenshots/workspace-dark.png" alt="Agy Desktop — трёхпанельный тёмный интерфейс с Inbox, стримингом Markdown, композером и доской Swarm" width="100%">
</p>

<details>
<summary><strong>Светлая тема (Adwaita Light)</strong></summary>
<br>
<p align="center">
  <img src="assets/screenshots/workspace-light.png" alt="Agy Desktop — трёхпанельный интерфейс в светлой теме Adwaita Light" width="100%">
</p>
</details>

### Правый инспектор: Git-ревью · Файлы проекта · Просмотр диффов

<p align="center">
  <img src="assets/screenshots/inspector-dark.png" alt="Правая рабочая панель: Git-инспектор, дерево файлов и просмотр диффов" width="100%">
</p>

### Стартовый экран · Палитра команд (`Ctrl+K`) · Нативные карточки чата

<table>
  <tr>
    <td width="56%" valign="top">
      <img src="assets/screenshots/start-dark.png" alt="Стартовый экран с Inbox, проектами и композером" width="100%">
    </td>
    <td width="44%" valign="top">
      <img src="assets/screenshots/palette-dark.png" alt="Fuzzy Command Palette (Ctrl+K)" width="100%">
    </td>
  </tr>
  <tr>
    <td width="56%" valign="top">
      <img src="assets/screenshots/cards-dark.png" alt="Интерактивная карточка уточнений, план выполнения и вывод терминала" width="100%">
    </td>
    <td width="44%" valign="top">
      <img src="assets/screenshots/stats-dark.png" alt="Окно квот и аналитики токенов" width="100%">
    </td>
  </tr>
</table>

### Настройки: Агент, темы, язык (`EN / RU / ZH-CN`) и Colloid-иконки

<table>
  <tr>
    <td width="50%" valign="top">
      <img src="assets/screenshots/preferences-dark.png" alt="Нативное окно настроек Libadwaita — Агент и безопасность" width="100%">
    </td>
    <td width="50%" valign="top">
      <img src="assets/screenshots/preferences-interface-dark.png" alt="Нативное окно настроек Libadwaita — Внешний вид, Colloid-иконки и язык интерфейса" width="100%">
    </td>
  </tr>
</table>

---

## Возможности

- **Нативная скорость GNOME / Wayland**: один скомпилированный Rust-бинарник, мгновенный старт, системные темы (Light/Dark/Accent), 106 встроенных symbolic-иконок Tabler и переключение вариантов Colloid-иконки приложения прямо из настроек.
- **100% нативная лента чата**: инкрементальный рендеринг Markdown на `pulldown-cmark`, подсветка кода на `GtkSourceView 5`, сворачиваемые блоки рассуждений, группировка вызовов инструментов, сводки правок и интерактивные карточки подтверждений.
- **Оркестрация Swarm и субагентов**: встроенные карточки прогресса Swarm в ленте и отдельная вкладка «Агент» с планом выполнения и управлением воркерами.
- **Встроенное рабочее пространство**: правая многовкладочная панель с **проводником файлов**, **Git-ревью и коммитами**, **Unified/Split Diff**, нативным многовкладочным **PTY-терминалом VTE4** и изолированным **WebKitGTK6 Preview** (можно отключить флагом `--no-default-features`).
- **Мульти-агентный ACP-транспорт**: работает поверх стандартного **Agent Client Protocol (JSON-RPC 2.0 over stdio)** — поддерживает Google Antigravity (`agy acp`), OpenCode (`opencode acp`) и любые кастомные ACP-агенты, а также оффлайн-режим `--mock`.
- **Встроенная локализация**: английский, русский и упрощённый китайский (`EN · RU · ZH-CN`).

---

## Установка (`x86_64` / `amd64`)

Готовые бинарные пакеты и файл контрольных сумм `SHA256SUMS` публикуются на
[странице релизов](https://github.com/mrcook1e-ai/antigravity-adwaita/releases) для
**Fedora 43–45**, **Ubuntu 26.04 LTS**, **Debian 13 (Trixie)** и **Arch Linux**:

### Fedora 43 / 44 / 45 (`.rpm`)

```bash
sudo dnf install ./agy-adwaita-0.3.0-1.fc45.x86_64.rpm
```

### Ubuntu 26.04 LTS / Debian 13 Trixie (`.deb`)

Скачайте `agy-adwaita_0.3.0-1~<distro>_amd64.deb` (где `<distro>` — `ubuntu26.04` или `debian13`) и установите:

```bash
sudo apt install ./agy-adwaita_0.3.0-1~ubuntu26.04_amd64.deb
```

### Arch Linux (`.pkg.tar.zst` или `PKGBUILD`)

Вариант А — установка готового пакета:

```bash
sudo pacman -U ./agy-adwaita-0.3.0-1-x86_64.pkg.tar.zst
```

Вариант Б — локальная сборка через `makepkg` (поместите `PKGBUILD` и `agy-adwaita.install` из ассетов релиза или `packaging/arch/` в чистую папку):

```bash
makepkg -si
```

### Первый запуск и требования

- **Основной бэкенд**: установите и авторизуйте Google Antigravity CLI (`agy`), либо укажите `opencode acp` / свой ACP-агент в **Настройки → Агент**.
- **Попробовать без `agy`**: запустите `agy-adwaita --mock` для мгновенного оффлайн-превью со встроенным mock-сервером.
- **Опциональные утилиты**: `git` (для Git-панели и worktrees) и `poppler-utils` / `poppler` (для предпросмотра PDF).

### Удаление

- **Fedora**: `sudo dnf remove agy-adwaita`
- **Ubuntu / Debian**: `sudo apt remove agy-adwaita`
- **Arch Linux**: `sudo pacman -R agy-adwaita`

Настройки пользователя и локальная история в `~/.config/agy-adwaita/` при удалении сохраняются.

---

## Сборка из исходников и развитие с помощью LLM

Репозиторий подготовлен к независимому развитию как разработчиками, так и ИИ-агентами:

- **[AGENTS.md](AGENTS.md)** — главный технический гайд для LLM и мейнтейнеров: полная карта модулей, инварианты потоков GTK4/Tokio и безопасности `RefCell`, контракты i18n/иконок и команды верификации.
- **[INSTALL.md](INSTALL.md)** — зависимости для дистрибутивов, сборка без WebKitGTK6 (`--no-default-features`), опциональный линкер `mold` и локальная сборка `.rpm`/`.deb`/Arch-пакетов.
- **[docs/README.md](docs/README.md)** — центр технической документации ([Архитектура](docs/ARCHITECTURE.md), [Руководство разработчика](docs/DEVELOPMENT.md), [Карта протокола ACP](docs/ACP_PROTOCOL_MAP.md), [UX-дизайн](docs/UX_DESIGN.md), [Дорожная карта](docs/ROADMAP.md)).
- **[CONTRIBUTING.ru.md](CONTRIBUTING.ru.md)** ([English](CONTRIBUTING.md)) — правила участия и чек-лист PR.

Быстрая локальная проверка:

```bash
cargo test --workspace --locked
cargo run -p agy-adwaita -- --mock
```

---

## Благодарности и лицензия

- Символические иконки интерфейса: курируемый набор [Tabler Icons](https://github.com/tabler/tabler-icons) (лицензия MIT — см. [TABLER_LICENSE.txt](crates/agy-adwaita/data/icons/TABLER_LICENSE.txt)).
- Построено на [gtk4-rs](https://gtk-rs.org/), [libadwaita-rs](https://world.pages.gitlab.gnome.org/Rust/libadwaita-rs/), `sourceview5`, `vte4`, `webkit6`, `pulldown-cmark` и `tokio`.
- Распространяется под двойной лицензией **[MIT](LICENSE-MIT) OR [Apache-2.0](LICENSE-APACHE)**.
