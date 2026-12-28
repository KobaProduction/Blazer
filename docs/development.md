# Локальная разработка и проверки

Версии Rust/rustfmt/Clippy задаёт `rust-toolchain.toml`, зависимости — `Cargo.lock`.
На свежем checkout сначала явно установить MSVC toolchain по README.
Все проверки используют `--locked`. Собственный код — MIT; manifest каждого
пакета наследует лицензию. Лицензии dependencies остаются своими: перед
доставкой артефакта сохранять применимые upstream notices и разрешения,
а не считать весь dependency graph автоматически MIT.

`unsafe_code` запрещён в собственном коде; это не утверждение об отсутствии
unsafe внутри third-party GUI/SDK dependencies.

## Ограничения Rust-кода

Все пределы включительные. Они действуют и для тестов. Не повышайте пороги
и не подавляйте диагностику ради прохождения проверки.

| Метрика | Максимум | Проверка |
| --- | ---: | --- |
| Размер файла | 500 строк | `cargo metrics` |
| Размер тела функции | 20 строк | Clippy `too_many_lines` |
| Когнитивная сложность | 15 | Clippy `cognitive_complexity` |
| Цикломатическая сложность | 10 | `cargo metrics` |
| Взвешенная сложность AST | 15 | `cargo metrics` |
| Глубина вложенности | 3 | `cargo metrics` |
| Количество аргументов | 5 | Clippy `too_many_arguments` |
| Булевы аргументы | 1 | Clippy `fn_params_excessive_bools` |
| Сложность типов | 150 | Clippy `type_complexity` |

`cargo metrics` разбирает через syn все файлы `.rs` в `src`, `tests` и `scripts`
до раскрытия макросов, включая ветви других платформ. Размер файла включает
пустые строки и комментарии. Для функции или метода цикломатическая сложность
равна единице плюс число решений. По одному решению добавляют `if`, цикл,
`let … else`, условие ветви `match`, `&&` и `||`. Сам `match` добавляет число
ветвей сверх первой. Оператор `?` отдельно не учитывается.

Вес AST равен числу решений плюс глубина внешних управляющих конструкций
для каждого `if`, цикла, `match` и `let … else`. Эти же конструкции определяют
вложенность. Ветви `else if` находятся на одном уровне. Замыкания учитываются
в теле родительской функции, локальные функции проверяются отдельно.

Пороги Clippy задаёт [clippy.toml](../clippy.toml), пакеты наследуют уровень
`forbid` из корневого манифеста. Clippy проверяет код, собранный для выбранной
платформы. Для запуска обоих анализаторов в Windows используйте
`pwsh -NoProfile -File scripts/verify.ps1 -Stage Lint`.

## Цикл разработки

Пакетировать изменения и проверять только затронутое поведение. Например,
для import guard запускать `cargo test --locked -p vpn-application`, для
ядро клиента и диагностика — соответствующий пакет. Не повторять успешные проверки
без изменения, сбоя или новой причины. Перед commit и push полную сборку
и тесты локально не запускать.

[Проверки Windows](../.github/workflows/windows.yml) выполняются в pull request
и в составе [workflow выпусков](../.github/workflows/releases.yml).
CI запускает этапы `verify.ps1` до `Test` включительно. Сборку Release выполняет
упаковщик один раз. В PR он собирает клиент без публикации и ключей подписи,
для Nightly и Stable — установщик. С комплектным `blazecore.exe` CI проверяет
импорт XHTTP и передачу данных через loopback. Ошибка блокирует публикацию.

GitHub Actions собирает релизные пакеты Windows, Linux и Android. Пуш в `main`
обновляет prerelease `nightly`, пуш тега `vX.Y` выпускает Stable.
Издатель проверяет пакеты всех платформ и формирует один манифест `release-manifest.json` для выпуска.
Compiler NSIS 3.13 загружается только по закреплённому SHA-256;
локально переиспользуется существующая установка. Контракт и приёмка:
[Windows installation](windows-installation.md).
Immutable Setup требует чистого checkout; стабильный выпуск дополнительно
требует точного тега. Для проверки незакоммиченной реализации используйте
`build-windows.ps1 -Configuration Release -DevelopmentInstaller`: артефакт
с текущим клиентом блокирует установку до UAC/SCM и не является релизом.

### Источник BlazeCore

[Каталог закреплений](../scripts/blazecore-release-pins.json) связывает каналы
Blazer с тегами ядра `vX.Y`. Для обновления одного канала добавьте запись
в `releases` и измените только его тег в `channels`. Сохраните запись для
второго канала. Версии клиента,
идентификаторы Android и ключи подписи остаются у каждого канала свои.

Для каждого выпуска один раз записаны коммит, версия контракта прокси и пары
SHA-256 архива и файла для каждой платформы. Сборщик проверяет оба хеша.
Windows (включая локальную сборку) использует `blazecore-windows-amd64.zip`,
Linux — `blazecore-linux-amd64.tar.gz`. Сборщик сверяет версию через `-V` и
получает лицензии из проверенного бинарника через `--licenses`.

При обновлении закрепления проверьте соответствие коммита тегу, приём конфигурации
JSON версии 1, прокси и готовность TUN с комплектной службой Windows.
Значение `proxy_contract: 1` отмечает проверенный интерфейс прокси.
В Windows сборщик и тесты комплектного EXE берут версию и SHA-256 из записи
выбранного канала. Для ручного запуска этих тестов задайте
`BLAZER_TEST_BLAZECORE_CHANNEL=stable` или `nightly` вместе с путём
`BLAZER_TEST_BLAZECORE_EXE`. По умолчанию тесты используют Nightly.
Резервные константы `APPROVED_ENGINE_*` в `src/infrastructure/client_engine/mod.rs`
должны соответствовать одной из записей действующих каналов.
Сборка macOS и iOS с подписью получает коммит из того же каталога при проверке
выпуска. Неподписанная сборка Apple использует канал Nightly.
Для проверки каталога и обработки архивов выполните
`pwsh -NoProfile -File scripts/test-blazecore-release-input.ps1`.

В Windows можно выбрать второй закреплённый выпуск для прокси.
Пакеты другого канала скачиваются в пользовательский каталог и применяются
при следующем подключении прокси. Выбор сохраняет SHA-256 конкретного архива.
При смене закрепления или утрате скачанного EXE используется комплектное ядро,
пока пользователь снова не выберет канал. TUN переключается только вместе с установкой,
которая обновляет защищённый бинарник и службу.

Упаковщик Linux [build-linux-packages.sh](../scripts/build-linux-packages.sh)
собирает `.deb` и `.rpm` для x86-64 с клиентом, закреплённым ядром и лицензиями.
Android использует `blazecore-android-arm64.zip`. В выпуске ядра `v0.49`
нет x86_64, а у ARMv7 сегменты ELF выровнены по 4 КиБ. Для этих ABI сборщик
компилирует библиотеку из закреплённого коммита с выравниванием 16 КиБ.
Версия для проверки JNI генерируется из того же закрепления.

Для разработки горячей замены параметр `-WorkspaceCore` собирает соседнее
рабочее дерево BlazeCore через `cargo build-local`. В Windows он доступен
только у Debug без установщика. В Android используйте `-DebugBuild` либо
`-Acceptance`. Локальная библиотека JNI сообщает версию Cargo без Git-суффикса;
Windows проверяет полную версию CLI и SHA-256 собранного EXE. Эти локальные
артефакты не заменяют закрепление для поставки. Windows и Android используют
[один локальный кэш ядра](#кэш-rust) для текущего toolchain. При сборке
локального Android-ядра упаковщик отключает incremental только для этого
процесса; вид APK, параметры NDK и подпись не меняются.

Для проверки опубликованной версии на эмуляторе x86_64 соберите
`scripts/build-android.ps1 -Acceptance -Abi x86_64` в PowerShell 7. Эмулятор с поддержкой arm64-v8a
позволяет проверить опубликованный бинарник: передайте `-Abi arm64-v8a`. Передайте запущенный тестовый
эмулятор в `python scripts/test-android-leastping.py --serial emulator-5556
--runtime-config`, заменив номер порта при необходимости. Проверяется смена
сервера и откат в активном TUN. Это не проверка физического Android-устройства.

### Проверка профиля XHTTP

Обычные тесты `vpn-infrastructure` в Windows импортируют синтетический профиль
`packet-up`, сохраняют его в каталоге с защитой DPAPI и заново открывают каталог.
Они проверяют параметры профиля в конфигурации Android TUN без APK и эмулятора.

После упаковки Windows CI использует комплектный `blazecore.exe` для проверки
конфигурации прокси и передачи данных по XHTTP через loopback. Проверку JNI
и трафика на Android проводят отдельно.

### WireGuard и anti-DPI

В ручной конфигурации выберите WireGuard или AmneziaWG. Форма и редактор
меняют один документ JSON v1. Импорт .conf допускает одного peer. Копирование
JSON включает закрытый ключ. Не отправляйте его в журналы и отчёты об ошибках.

В разделе маршрутизации добавьте правило direct и откройте настройки anti-DPI.
Пример локальной политики для прямых маршрутов

```json
{
  "anti_dpi_profiles": {
    "web": { "strategy": "tls_record_split" }
  },
  "anti_dpi": "web"
}
```

Для автоматического выбора замените поле `anti_dpi` полем
`"anti_dpi_auto": {"target":"https://example.org/health","profiles":["web"]}`.
Укажите разрешённый для проверок HTTPS-адрес. В подписке словарь профилей
находится в `settings.anti_dpi_profiles`, а привязка размещается на том же
уровне, что `match` и `action` соответствующего прямого правила.

Примеры для PowerShell 7 из каталога dist/windows/client. Замените идентификаторы
на UUID из каталога. Blazer собран как графическое приложение Windows. Дождитесь
выхода каждого процесса, чтобы он освободил блокировку каталога.

```powershell
function Invoke-BlazerCommand([string]$Command, [string]$Data = '') {
    $info = [Diagnostics.ProcessStartInfo]::new((Resolve-Path .\blazer.exe).Path, "--cli $Command")
    $info.UseShellExecute = $false
    $info.RedirectStandardInput = $true
    $info.RedirectStandardOutput = $true
    $process = [Diagnostics.Process]::Start($info)
    try {
        $process.StandardInput.Write($Data)
        $process.StandardInput.Close()
        $output = $process.StandardOutput.ReadToEnd()
        $process.WaitForExit()
        if ($process.ExitCode) { throw "Blazer exited with $($process.ExitCode)" }
        $output
    } finally {
        $process.Dispose()
    }
}

Invoke-BlazerCommand 'wireguard import' (Get-Content -Raw .\peer.conf)
Invoke-BlazerCommand 'wireguard edit PROFILE_UUID' (Get-Content -Raw .\peer.json)
Invoke-BlazerCommand 'anti-dpi set ROUTING_UUID' (Get-Content -Raw .\policy.json)
Invoke-BlazerCommand 'anti-dpi show ROUTING_UUID'
Invoke-BlazerCommand 'anti-dpi source SUBSCRIPTION_UUID ROUTING_UUID'
Invoke-BlazerCommand 'routing source SUBSCRIPTION_UUID auto'
```

Вместо UUID политики команда `anti-dpi source` принимает `auto`, `global`
или `off`. Для явного вывода JSON используйте `wireguard export PROFILE_UUID`
или `anti-dpi export ROUTING_UUID`. Вывод WireGuard содержит ключи.
При проверке смените источник, обновите подписку и убедитесь, что сохранился
личный выбор. С ядром v0.33 правки конфигурации внутри ядра можно применять
без переподключения: проверяйте неизменность прокси или Android TUN и
подтверждение новой ревизии ядром. Переподключение требуется для изменений
параметров самого VPN-интерфейса.

### Подпись пакетов Android

| Секрет | Значение |
| --- | --- |
| `BLAZER_ANDROID_STABLE_SIGNING_KEY` | PKCS#12-файл Stable в Base64 |
| `BLAZER_ANDROID_STABLE_STORE_PASSWORD` | Общий пароль файла и ключа Stable |
| `BLAZER_ANDROID_NIGHTLY_SIGNING_KEY` | PKCS#12-файл Nightly в Base64 |
| `BLAZER_ANDROID_NIGHTLY_STORE_PASSWORD` | Общий пароль файла и ключа Nightly |

В обоих файлах alias ключа по умолчанию — `blazer`. Для Stable настройте
защищённое окружение `stable` в GitHub с этими двумя секретами, ограничением
тегов `v*`, подтверждением и публичной переменной
`BLAZER_ANDROID_STABLE_CERT_SHA256` (64 hex). Публичный отпечаток Nightly
закреплён в workflow. Сборщик сверяет отпечаток ключа до сборки и проверяет
сертификат подписанного APK перед передачей издателю.
Скрипт `scripts/build-android.ps1` без параметров собирает
локальный Nightly из рабочего дерева. Этот режим читает `.env` по образцу
`.env.example` и передаёт пароль только процессу `apksigner`. Android принимает
обновление Nightly поверх уже установленного APK с тем же ключом, если код
версии нового APK не меньше установленного. Локальный Nightly использует формулу
кода версии APK из GitHub или заданный вручную `-VersionCode`.

При переходе со старых общих имён владелец должен заново добавить сохранённые
файлы и пароли под указанными именами: GitHub не позволяет прочитать значения
существующих секретов. Для Stable сохраните действующий production-ключ,
для Nightly используйте отдельный ключ. Прежние общие имена больше не читаются;
workflow требует отдельные значения для каждого канала. Ключ Nightly и `.env`
храните в локальных файлах, исключённых из Git. Для Stable используйте хранилище
секретов GitHub Actions и защищённую резервную копию.

## Управление запущенным клиентом

В Windows используйте `blazer --cli runtime status`, в Linux —
`blazer-linux --cli runtime status`. Команды передаются работающему
экземпляру текущего пользователя. В ответе `dirty` показывает наличие
черновика, `pending_reconnect` показывает расхождение с активным соединением.

| Команда после `runtime` | Действие |
| --- | --- |
| `select UUID` | Переключиться на другой сервер из каталога |
| `profile UUID` | Заменить параметры активного локального профиля из stdin |
| `wireguard UUID` | Обновить активный локальный профиль WireGuard из stdin |
| `anti-dpi UUID` | Передать JSON блока Anti-DPI профиля маршрутизации из stdin |
| `rollback` | Отменить последнюю правку черновика |
| `revert` | Вернуться к сохранённому каталогу |
| `save` | Сохранить каталог после применения |

Лимит stdin составляет 64 КиБ. При таймауте сначала запросите статус.
Проверяйте флаг ожидающего переподключения даже после принятия команды.
Для TUN ядро должно подтвердить поддержку preserves_tun или runtimeConfig.
При отсутствии поддержки клиент оставляет правки в памяти. Поле update_error
различает отказ, несовместимые пути, конфликт и неопределённый результат.

## Как сейчас выпускаются Nightly и Stable

Действующий [workflow релизов](../.github/workflows/releases.yml) обновляет
Nightly после пуша в `main`. Stable запускается отдельно: новый тег `vX.Y` должен
указывать на выбранный коммит, который уже входит в `main`. Этот тег не
перемещают. GitHub Actions собирает Windows, Linux и Android и публикует
Stable только после проверки всех пакетов.

### Возможная отдельная проверка ветки `stable`

Следующий триггер пока не включён. Если его добавят, отдельный workflow сможет
собирать кандидат Android при пуше в `stable`, не публикуя его:

```yaml
on:
  push:
    branches: [stable]
```

Для такой проверки используют коммит из события push, версию из workspace и
закреплённый BlazeCore. Собранный кандидат сохраняют как артефакт проверки по
SHA коммита. Это не меняет действующий выпуск Stable по тегу `vX.Y` на коммите
из `main`.

## Кэш Rust

Локальные упаковщики и `verify.ps1` используют один корень для артефактов Cargo:

- Windows: `%LOCALAPPDATA%/KobaProduction/rust-target/v1`.
- Linux/WSL: `${XDG_CACHE_HOME:-$HOME/.cache}/kobaproduction/rust-target/v1`
  на нативной файловой системе Linux. Не направляйте WSL в кэш Windows.

Схема внутри корня: `<blazer|blazecore>/<версия>-<host-triple>`.
Cargo самостоятельно разделяет host-инструменты, целевые ABI и профили
`debug`/`release`. Локальное ядро Windows и Android использует тот же каталог,
что launcher BlazeCore для этого toolchain. Для сборки из закреплённого коммита
ядро использует изолированную ветку `pinned/<commit>`, чтобы не брать библиотеку
из рабочего дерева. APK, установщики, ключи подписи, SDK и загруженные
проверенные пакеты остаются на прежних местах.

Не меняйте путь между повторными сборками. `KOBA_RUST_TARGET_ROOT` задаёт
абсолютный корень на локальном диске. `CARGO_TARGET_DIR` в процессе упаковщика
переопределяет только кэш клиента, а абсолютный `BLAZECORE_TARGET_DIR` только
рабочее ядро, не pinned-сборку. Перед тяжёлой сборкой скрипты требуют 8 ГиБ
свободного места на диске кэша. Они его не очищают.

Обычный `cargo` и IDE не читают окружение упаковщика. Для совместного кэша в
PowerShell из корня Blazer задайте те же параметры именно в окружении
терминала или запуска Cargo в IDE:

```powershell
. ./scripts/cargo-cache.ps1
$env:CARGO_TARGET_DIR = Get-BlazerCargoTargetDirectory $PWD.Path
$env:CARGO_BUILD_TARGET = 'x86_64-pc-windows-msvc'
```

Переменные действуют только в данном процессе. В Linux используйте свой
целевой triple. Старые выходы в `target` не мигрируют автоматически.

## Команды и gate

`scripts/verify.ps1` проверяет архитектуру, формат, метрики Rust, Clippy, типы, тесты
и release-build Blazer для Windows MSVC со всеми режимами запуска.
Параметр `-Stage` выбирает
этап `Architecture`, `Format`, `Lint`, `Check`, `Test` или `Build`.
Локальный пакет Blazer создаёт
[`scripts/build-windows.ps1`](../scripts/build-windows.ps1).
`cargo lint` и `cargo typecheck` — короткие host-native команды.

Для разработки используйте обычный Debug и постоянную папку
`dist/windows/client`. Указывайте
`-Configuration Release` для оптимизированного пакета. Оба профиля
переиспользуют [общую папку кэша Rust](#кэш-rust), разделённую Cargo по
профилям и целям.
В dev и test сохраняются номера строк для backtrace собственного кода,
отключены incremental и отладочная информация зависимостей. Это ограничивает
рост локального кеша ценой более долгой повторной компиляции изменённых пакетов.
[Профили Cargo и скорость сборки](https://doc.rust-lang.org/cargo/guide/build-performance.html)

Windows-скрипт заменяет только файлы пакета и переиспользует уже проверенный
`blazecore.exe`, если его SHA‑256 совпадает. Запустите один
экземпляр упаковщика за раз. Если Windows удерживает exe, закройте
Blazer и повторите ту же команду. Для Android
используйте `scripts/build-android.ps1` и сохраняйте тот же путь к APK.
Скрипт заменяет APK после проверки подписи и удаляет временные файлы упаковки.

Architecture gate контролирует направление зависимостей, MIT/lint inheritance
и GUI-free headless dependency tree. Полные тесты включают 1 MiB guard,
explicit import errors, engine absence, bounded ring/drop counter,
snapshot без новых событий и отказ экспорта. Headless subprocess проверяется
с OTEL env, указывающими на local test listener: соединений быть не должно.
Это не тест настоящего VPN data path.

## Локальные hooks и публикация

После clone установить `git config --local core.hooksPath .githooks`.
`.githooks/pre-push` должен быть исполняемым. Он проверяет через Git новые
строки на ошибки в пробелах и маркеры конфликтов. Ошибка блокирует push.
Не использовать `--no-verify`.
Credentials/подписки/ключи не должны попадать в Git, логи или артефакты.

GUI/runtime и performance evidence собираются отдельно от build/test.
Методика измерений: [performance](performance.md). Не называть заглушку
Normalizer/Engine реализованным importer или VPN и не выдавать parity,
мобильную поддержку либо экономию энергии без отдельных доказательств.
