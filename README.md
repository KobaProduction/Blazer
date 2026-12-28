# Blazer

Нативный VPN-клиент на Rust с общим адаптивным интерфейсом egui.
Состояние сборок Windows, Android, Linux, macOS и iOS описано в
[платформенном контракте](docs/platforms.md).
Репозиторий: [KobaProduction/Blazer](https://github.com/KobaProduction/Blazer).
Собственный код — [MIT](LICENSE).

Цель — клиент с собственным ядром BlazeCore, низким расходом ресурсов,
подписками и знакомым управлением. Полный замысел и критерии:
[product requirements](docs/product-requirements.md);
поведение референса и границы паритета: [Happ](docs/reference-behavior.md).

В Windows проверены импорт и обновление подписок, сохранение каталога
через DPAPI и локальный SOCKS5/HTTP-прокси через BlazeCore. GUI и консольный
интерфейс используют одно ядро клиента. Режим TUN в Windows подключается
к установленной службе BlazeCoreTun. Режим «Системный прокси» подключает
локальный HTTP-прокси BlazeCore к пользовательским настройкам Windows.
Собственные правила маршрутизации и полные Xray-конфиги с `AsIs` и балансировщиками
`roundRobin` и `leastPing` проверены реальным трафиком Windows. Для `leastPing`
ядро клиента выполняет общие проверки observatory и переключает новые соединения
по состоянию выходов, сохраняя открытые потоки. Конфигурация сохраняется одним
групповым профилем с исходным JSON; подписки, Base64-обновление и ручной импорт
используют общий сценарий. Поддержанные поля и границы проверки описаны в
[приёмке маршрутизации и балансировщиков](docs/xray-balancer-acceptance.md).

Android использует тот же Rust-наблюдатель через JNI selector API одной сессии
BlazeCore TUN. На Android 15 x86_64 проверены переключение leastPing при отказе,
резервный выход, восстановление и сохранение открытого потока. Nightly собирает
ядро для `x86_64`, `arm64-v8a` и `armeabi-v7a` из одного коммита BlazeCore.
Для ARM-устройств и Apple Packet Tunnel требуется отдельная сетевая приёмка.

## Установка и запуск

Текущий проверяемый target — Windows x64 MSVC. Нужны Git, PowerShell 7,
rustup, Visual Studio Build Tools с Desktop development with C++, MSVC x64
и Windows SDK. До первого Cargo на свежем checkout установить pinned toolchain:

```powershell
cd C:\Users\Koba\VPN\Blazer
rustup toolchain install 1.95.0-x86_64-pc-windows-msvc --profile minimal --component rustfmt,clippy
git config --local core.hooksPath .githooks
. ./scripts/cargo-cache.ps1
$env:CARGO_TARGET_DIR = Get-BlazerCargoTargetDirectory $PWD.Path
$env:CARGO_BUILD_TARGET = 'x86_64-pc-windows-msvc'
cargo run --locked -p blazer --bin blazer
```

Для подключения в Windows выполните `./scripts/build-windows.ps1` и запустите
`dist/windows/client/blazer.exe`. Сборщик положит рядом закреплённый `blazecore.exe`
с поддержкой JSON версии 1. Перед запуском ядра клиент сверяет его SHA-256.
Для `cargo run` поместите этот же файл рядом с исполняемым файлом клиента.

Откройте корень в RustRover как Cargo workspace. Чтобы IDE использовала тот же
кэш, задайте указанные выше `CARGO_TARGET_DIR` и `CARGO_BUILD_TARGET` в её
окружении Cargo и Run/Debug. GUI использует egui/eframe + Glow.
Для консольного запуска того же приложения передайте `--cli`:

```powershell
cd C:\Users\Koba\VPN\Blazer
cargo run --locked -p blazer -- --cli status
```

`status` сообщает состояние и доступность режимов, затем завершает процесс.
`profiles`, `subscriptions`, `settings` и `diagnostics` читают состояние
ядра клиента. `profile select|test|remove <uuid>` работает с каталогом,
`subscription rename <uuid> <название>` меняет имя без скачивания подписки.
`profiles test` и `subscription test <uuid>` проверяют серверы всего каталога
или выбранной подписки. TCP измеряет время SOCKS CONNECT до хоста и порта
адреса проверки. HTTP(S) измеряет ответ GET или HEAD через тот же прокси.
«Авто» выбирает TCP для SOCKS5 и HTTP CONNECT, для остальных профилей — HTTP(S).
В «Прокси» доступны «Авто», TCP и HTTP(S). У TUN отдельный выбор метода.
ICMP доступен в активном TUN для WireGuard и AmneziaWG с поддержкой замера
в BlazeCore. IP-адрес для ICMP задаётся отдельно. Ядро ждёт удалённый Echo Reply. При активном TUN на Windows
и Android пинг текущего профиля использует защищённый вход действующего ядра.
На Android для пинга сначала подключите профиль.
В «Настройки → Пинг» сохраняются метод, GET/HEAD, адрес проверки, таймаут
250–10000 мс, прогрев, 1–5 измерений и стратегия результата. По умолчанию в
«Авто» выполняются два измерения. Для HTTP прогрев можно отключить.
Время установления TCP/TLS исключается из прогретых замеров. Если сервер
закрывает прогретое соединение, приложение сообщает об этом.
Те же настройки читает `blazer --cli ping-settings`. Для прокси передайте
`auto`, `tcp` или `proxy` (HTTP(S)). Добавьте `tun` перед методом, чтобы
изменить настройку TUN. Для `tun icmp` укажите IP-адрес в stdin. Для остальных
методов передайте GET/HEAD, таймаут, `warmup`/`cold`, число измерений и стратегию;
адрес проверки читается из stdin, например:

```powershell
'https://connectivitycheck.gstatic.com/generate_204' | .\dist\windows\client\blazer.exe --cli ping-settings proxy head 5000 warmup 3 median
```

Полный список команд показывает `blazer --cli --help`. URL и конфиги
передаются через стандартный ввод до EOF.
В Windows файлы WireGuard и AmneziaWG `.conf` можно открыть через
«Добавить конфигурацию → Открыть файл». Ссылки Amnezia `vpn://` с готовым
профилем WireGuard или AmneziaWG можно вставить, загрузить из файла
или считать из QR-кода с этой ссылкой. Там же принимаются нативные
клиентские профили BlazeCore в JSON версии 1. Те же форматы принимает
`blazer --cli import`.
В Windows аргумент `blazer://add/{url}` заполняет форму импорта. Если Blazer
уже открыт в этом сеансе Windows, ссылка поступает в открытое окно после
завершения редактирования или закрытия диалога. Импорт выполняется после сохранения формы.
Для локального прокси через проверенный BlazeCore есть команда `proxy`,
для системного прокси Windows — `system-proxy`. Обе команды работают до Enter или EOF.
Системный режим временно отключает PAC/WPAD и восстанавливает прежние
настройки при отключении и завершении клиента. Его правила маршрутизации
применяются к приложениям, которые используют прокси Windows. Профиль
маршрутизации можно сохранить и назначить из консольного клиента.

```powershell
@'
dns automatic
block domain blocked.example
direct cidr 192.0.2.0/24
'@ | cargo run --locked -p blazer -- --cli routing add "Локальная сеть"
cargo run --locked -p blazer -- --cli routing
$profileUuid = Read-Host 'UUID профиля из строки routing_profile'
cargo run --locked -p blazer -- --cli routing assign global $profileUuid enabled
```

В последней команде укажите UUID из `routing`. Настройки применяются при
следующем подключении LocalProxy.

Для системного туннеля есть команда `tun` и [инструкция по установке BlazeCoreTun](docs/platforms.md).
Доступные режимы и переменные окружения описаны в [архитектуре](docs/architecture.md).

## Сборка для iPhone и Mac

Для локальной сборки разместите `Blazer` и `BlazeCore` рядом на Mac с Xcode,
Python 3 и PowerShell 7. Можно использовать распакованные исходники без `.git`.
Из корня Blazer установите закреплённые версии Rust и цели для iPhone.

```sh
rustup toolchain install 1.95.0 --profile minimal
rustup toolchain install 1.99.1 --profile minimal --component llvm-tools
rustup target add --toolchain 1.95.0 aarch64-apple-ios
rustup target add --toolchain 1.99.1 aarch64-apple-ios
security find-identity -v -p codesigning
```

Для проверки сборки приложений и расширений без сертификатов Apple
выполните на Mac с соседним BlazeCore

```sh
bash scripts/build-apple.sh macos-tunnel --unsigned-check
bash scripts/build-apple.sh ios-device --unsigned-check
```

Проверочные пакеты сохраняются в `target/apple/<target>/unsigned/Blazer.app`.
Сборки Nightly для Mac и iPhone доступны 7 дней в [GitHub Actions](https://github.com/KobaProduction/Blazer/actions/workflows/releases.yml).
Откройте запуск для `main` и раздел **Artifacts**. Если оба режима подписи
выключены, там будут два архива с `Blazer.app`.

- Mac с Apple Silicon — `Blazer-nightly-X.Y.N-macos-tunnel-arm64-unsigned.tar.gz`.
- iPhone — `Blazer-nightly-X.Y.N-ios-device-arm64-unsigned.tar.gz`.

Для проверки внутренней подписи доступны пакеты `self-signed`.
Они не дают права установить приложение на iPhone или активировать VPN на Mac.
Для этого нужны сертификаты и профили Apple. [Инструкция для Nightly и Stable](docs/apple-signing.md)
описывает выбор режима, получение архивов и переход на сертификаты Apple.

Для локальной установки на iPhone с iOS 16 или новее подготовьте
сертификат Apple Development и два [профиля разработки](https://developer.apple.com/help/account/provisioning-profiles/create-a-development-provisioning-profile)
для `com.kobaproduction.blazer` и `com.kobaproduction.blazer.tunnel`.
В обоих включите Network Extensions с Packet Tunnel, один сертификат и
нужное устройство. Укажите полный отпечаток сертификата из вывода
`security` и абсолютные пути к профилям, затем запустите сборку.

```sh
export BLAZER_IOS_SIGN_IDENTITY='<отпечаток>'
export BLAZER_IOS_APP_PROFILE="$HOME/Profiles/Blazer.mobileprovision"
export BLAZER_IOS_TUNNEL_PROFILE="$HOME/Profiles/BlazerTunnel.mobileprovision"
export BLAZER_APPLE_BUILD_NUMBER=1
bash scripts/build-apple.sh ios-device --workspace-core
```

Установочный архив находится в `target/apple/aarch64-apple-ios/Blazer.ipa`.
Для установки через Xcode откройте **Window → Devices and Simulators**,
выберите подключённый iPhone и добавьте приложение через **Installed Apps**.
Для установки сборки разработки включите [режим разработчика](https://developer.apple.com/documentation/xcode/enabling-developer-mode-on-a-device).
Распространение через TestFlight и App Store требует отдельной процедуры.

Для симулятора на Apple Silicon замените цель Rust клиента на
`aarch64-apple-ios-sim`, на Intel — `x86_64-apple-ios`. Запустите
`bash scripts/build-apple.sh ios-simulator`. Системный VPN проверяют на устройстве.

На macOS 13 или новее команда `bash scripts/build-apple.sh macos --workspace-core`
собирает `Blazer.app` с локальным прокси. Для VPN используйте
`bash scripts/build-apple.sh macos-tunnel --workspace-core` после
[настройки подписи и системного расширения](docs/platforms.md#сборки-apple).
Каждая команда выводит путь к собранному пакету.

## Сборка для Android

На Windows сначала проверьте, где уже установлены Android SDK и Java.
Используйте один каталог SDK с правом записи вне рабочих каталогов Codex,
например `%LOCALAPPDATA%\Android\Sdk`. Для сборки подходит существующая
установка Java 17 или новее с `javac` и `keytool` в каталоге `bin`.
Храните SDK, Java и данные эмулятора вне рабочих каталогов Codex.

1. В SDK Manager установите Android SDK Platform 35 (`platforms;android-35`),
   Build-Tools 35.0.1 (`build-tools;35.0.1`), NDK r27c
   (`ndk;27.2.12479018`), Platform-Tools и Command-line Tools (latest).
   Для выбора точной версии включите **Show Package Details**.
2. В переменных среды пользователя Windows задайте `ANDROID_HOME` как
   полный путь к выбранному SDK, а `JAVA_HOME` как корень действующей
   установки Java.
   В пользовательский `Path` добавьте `%ANDROID_HOME%\platform-tools` для
   `adb` и `%ANDROID_HOME%\cmdline-tools\latest\bin` для `sdkmanager`.
   Откройте новый терминал, чтобы он получил эти переменные.
3. Для тестирования на виртуальном устройстве установите Android Emulator
   и подходящий системный образ, добавьте `%ANDROID_HOME%\emulator`
   в пользовательский `Path` и оставьте AVD в `%USERPROFILE%\.android\avd`.
   Для сборки APK достаточно пакетов из шага 1.

[Переменные среды Android SDK](https://developer.android.com/tools/variables) ·
[Пакеты SDK и sdkmanager](https://developer.android.com/tools/sdkmanager)

Заполните `.env` по образцу `.env.example`. Нужны ключ Nightly в формате
PKCS#12 и его пароль. Установите Android targets для клиента и соберите APK.
Для ARM64 скрипт скачивает проверенную библиотеку BlazeCore. Для x86_64 и ARMv7
он подготавливает Rust и собирает ядро из того же коммита.

```powershell
cd C:\Users\Koba\VPN\Blazer
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
pwsh -NoProfile -File scripts/build-android.ps1
```

Скрипт без параметров собирает `target/android/Blazer-nightly-local.apk`
с идентификатором `com.kobaproduction.blazer.nightly`. Можно собирать из рабочего
дерева с незакоммиченными правками. Устанавливайте и обновляйте этот APK на
тестовом эмуляторе или устройстве через `adb install -r`. В APK входят
`x86_64`, `arm64-v8a` и `armeabi-v7a`. Параметр `-Abi` позволяет выбрать одну архитектуру.

Для сборки ядра Android скрипт берёт закреплённый Git-коммит из соседнего репозитория
BlazeCore либо из GitHub. Исходники хранятся в `target/android`, а компиляция
использует [общий кэш Rust](docs/development.md#кэш-rust) с отдельной
веткой для закреплённого коммита.
Для проверки системного VPN в отладочном APK передайте `-DebugBuild -WithBlazeCore`.
Режим `-Acceptance` включает ядро автоматически. Для проверки локальных
изменений в соседнем BlazeCore используйте `-Acceptance -WorkspaceCore -Abi x86_64`
или `-DebugBuild -WorkspaceCore`. Этот режим не использует закреплённый выпуск,
не допускает подписи релизным ключом и требует JNI для проверки конфигурации
и её обновления в работающем туннеле.
Текущий статус функций описан в [платформенном контракте](docs/platforms.md).

`-DebugBuild` создаёт `target/android/blazer-debug.apk` с локальной debug-подписью
и application ID `com.kobaproduction.blazer.debug`. Acceptance использует
`com.kobaproduction.blazer.acceptance`. Оба режима по умолчанию собирают x86-64.
GitHub Actions выбирает `-Release` для публикуемого Nightly и `-Stable`
для выпуска по тегу `vX.Y`.

## Пакеты Windows

Соберите пакет Blazer для Windows x64:

```powershell
cd C:\Users\Koba\VPN\Blazer
pwsh -NoProfile -File scripts/build-windows.ps1
```

Один `dist/windows/client/blazer.exe` запускает окно без параметров и консоль
через `--cli`. Debug-сборка также поддерживает `--demo` и
[захват PNG](docs/frontend.md#проверки-и-доказанность).

По умолчанию скрипт собирает Debug. Для Release передайте
`-Configuration Release`.
`-Configuration Release -Installer` дополнительно собирает единый Windows
Setup с клиентом, закреплённым BlazeCore, Wintun и управлением службой туннеля.
Сборка Nightly требует чистого checkout. Для незакоммиченных исходников есть
`-Configuration Release -DevelopmentInstaller`: неустанавливаемый compile-check
артефакт с текущим клиентом, без публикации и без заявления immutable identity.
Установщик использует мастер NSIS с русским и английским интерфейсом;
целевой каталог — `C:\Program Files\Blazer`, только для статической поставки.
Журналы, восстановление и временный staging установщика находятся в защищённом
`CommonApplicationData\KobaProduction\Blazer` (обычно `%ProgramData%\KobaProduction\Blazer`);
профили и настройки клиента остаются в `%LocalAppData%\Blazer`.
`-OutputDirectory` меняет общую родительскую папку пакетов.
Публичный Windows Setup включает закреплённый выпуск BlazeCore своего канала.
Подготовка опубликованных артефактов и проверка совместимости описаны
в [разработке](docs/development.md#источник-blazecore).
В «Настройках» в блоке «BlazeCore для системного прокси» по умолчанию выбран
канал сборки Blazer. Другой канал можно скачать и выбрать. Клиент проверяет
файлы перед выбором. Следующее подключение прокси использует выбранный канал.
TUN использует защищённую поставку Windows Setup.
Для локальной разработки доступны `-BlazeCorePath` и `-BlazeCoreLicensePath`
с ранее утверждёнными бинарником и лицензией.

## Версии и обновления

Версию выпуска Stable задаёт Git-тег `vX.Y`, например `v0.1`. В Windows её показывают `blazer --version`,
свойства EXE и экран «О программе». В Linux версия доступна через `blazer-linux --version`.
Для обычных локальных сборок версия берётся из `Cargo.toml`. Android использует
Nightly и Stable как каналы выпуска и выбирает GitHub или Google Play по способу
установки. В GitHub Actions можно включить подпись iOS для установки
на зарегистрированные устройства по схеме Ad Hoc. Поставка через App Store или TestFlight требует
отдельной настройки.

`-Configuration Release -StableInstaller` собирает Windows Setup из чистого checkout
тега для [GitHub Releases](https://github.com/KobaProduction/Blazer/releases).
Пуш в `main` обновляет единый выпуск [Nightly](https://github.com/KobaProduction/Blazer/releases/tag/nightly).
Stable публикуется по тегу `vX.Y`. В каждом выпуске четыре пакета из одного
коммита и общий манифест `release-manifest.json`. Для Ubuntu и совместимых систем скачайте
`.deb`, для Fedora и совместимых систем — `.rpm`. Nightly отображается как
`Nightly X.Y.N`, где `N` начинается с 1 на коммите, задающем новую базовую версию `X.Y` в `Cargo.toml`. Каждый следующий коммит в основной истории увеличивает `N` на один.
Установщики используют полную версию, например `Blazer-nightly-0.2.1-android.apk`.
Встроенное обновление использует канал установленного клиента. Чтобы перейти
между Nightly и Stable, вручную запустите Setup нужного канала с той же или
более новой версией `X.Y`. В заголовке мастера указан выбранный канал.
В Windows проверьте обновления в разделе «О программе» и скачайте установщик.
После проверки файла нажмите «Установить». Сразу появится UAC, затем мастер,
в котором нужно подтвердить установку. Отмена мастера или UAC оставляет
приложение открытым. [Установка и границы проверки](docs/windows-installation.md) ·
[Контракт выпусков](docs/architecture.md#версионирование-и-выпуски) ·
[Обновления Linux и Android](docs/platforms.md)

## Проверки Windows

GitHub Actions выполняет проверки в pull request и перед публикацией
Nightly или Stable. Локальные commit и push не запускают сборку и тесты.
Для ручной проверки всего проекта в Windows выполните

```powershell
cd C:\Users\Koba\VPN\Blazer
pwsh -NoProfile -File scripts/verify.ps1
```

Gate проверяет границы слоёв и отсутствие GUI в headless-графе,
формат, [девять метрик Rust](docs/development.md#ограничения-rust-кода),
Clippy, компиляцию, тесты и release-build.
Результаты Cargo находятся в `x86_64-pc-windows-msvc/release` внутри
[кэша Rust](docs/development.md#кэш-rust).
[Локальный цикл, хуки и отдельные этапы](docs/development.md#цикл-разработки).

## Карта

| Область | Путь |
| --- | --- |
| Домен | `src/domain` |
| Сценарии и типизированные порты | `src/application` |
| Внешние адаптеры | `src/infrastructure` |
| Ядро клиента, состояние и диагностика | `src/client-core` |
| Общие контроллеры и модели представления | `src/presentation/shared` |
| Общий нативный интерфейс и компоновки | `src/presentation/client-ui` |
| Платформенные оболочки | `src/platform/{windows,android,linux,macos,ios}` |
| Консольный интерфейс | `src/presentation/client-cli` |

У проекта один общий каталог `src/`. В каждом пакете `Cargo.toml` явно
указывает его входной файл. Windows выбирает режим в одном `main.rs`,
Android-библиотека собирается из `src/platform/android/android.rs`.
| AI-agent entry map | [AGENTS.md](AGENTS.md) |
| Архитектура и integration boundaries | [architecture](docs/architecture.md) |
| Windows и будущие платформы | [platforms](docs/platforms.md) |
| Измерение ресурсов | [performance](docs/performance.md) |

По умолчанию экспорт телеметрии OTLP не настроен. Его можно включить в
«Настройки → Телеметрия» или через переменные окружения OpenTelemetry.
Для отправки учётных данных удалённому коллектору обязателен HTTPS.
Локальный буфер хранит до 128 диагностических событий без данных подписок,
адресов и секретов. [Параметры телеметрии](docs/architecture.md#opentelemetry-и-диагностика).
Локальный `.env` читает упаковщик Android Nightly.
Проверки Android не заменяют отдельную приёмку Linux, macOS, iOS или OpenWrt.
Задачи и незавершённая работа ведутся в GitHub Issues, не в Markdown backlog.
