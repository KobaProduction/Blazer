# Локальная разработка и проверки

Версии Rust/rustfmt/Clippy задаёт `rust-toolchain.toml`, зависимости — `Cargo.lock`.
На свежем checkout сначала явно установить MSVC toolchain по README.
Все проверки используют `--locked`. Собственный код — MIT; manifest каждого
пакета наследует лицензию. Лицензии dependencies остаются своими: перед
доставкой артефакта сохранять применимые upstream notices и разрешения,
а не считать весь dependency graph автоматически MIT.

Когнитивная сложность функций максимум **15**, порог в `clippy.toml`,
уровень `forbid` во всех пакетах. Не повышать порог и не подавлять правило.
`unsafe_code` запрещён в собственном коде; это не утверждение об отсутствии
unsafe внутри third-party GUI/SDK dependencies.

## Цикл разработки

Пакетировать изменения и проверять только затронутое поведение. Например,
для import guard запускать `cargo test --locked -p vpn-application`, для
ядро клиента и диагностика — соответствующий пакет. Не повторять успешные проверки
без изменения, сбоя или новой причины. После стабилизации выполнить один
полный финальный gate перед commit/отправкой изменений.

Проверки выполняются локально, включая обязательный pre-push.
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

Для первого выпуска или смены закреплённого ядра Windows задайте URL установщика
с нужным ядром через `BLAZER_WINDOWS_CORE_SETUP_URL`. Последующие сборки извлекают
ядро и лицензии из опубликованного Windows Setup. Для Android и Linux сборщик компилирует BlazeCore из коммита,
указанного в [`scripts/blazecore-source.ps1`](../scripts/blazecore-source.ps1).
Упаковщик Linux [`scripts/build-linux-packages.sh`](../scripts/build-linux-packages.sh)
собирает `.deb` и `.rpm` для x86-64. Оба пакета содержат клиент, закреплённый
BlazeCore, лицензии и пункт меню.
Отдельные ключи Android Stable и Nightly задаются четырьмя секретами GitHub Actions:

| Секрет | Значение |
| --- | --- |
| `BLAZER_ANDROID_STABLE_SIGNING_KEY` | PKCS#12-файл Stable в Base64 |
| `BLAZER_ANDROID_STABLE_STORE_PASSWORD` | Общий пароль файла и ключа Stable |
| `BLAZER_ANDROID_NIGHTLY_SIGNING_KEY` | PKCS#12-файл Nightly в Base64 |
| `BLAZER_ANDROID_NIGHTLY_STORE_PASSWORD` | Общий пароль файла и ключа Nightly |

В обоих файлах alias ключа по умолчанию — `blazer`. Production-подпись Stable
выполняется только в GitHub Actions на теге `vX.Y`. Сборка из `main` получает
только секреты Nightly. Скрипт `scripts/build-android.ps1` без параметров собирает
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

## CI для ветки `stable`

После включения отдельный workflow будет собирать кандидат Android Stable
при каждом пуше в ветку `stable`.

```yaml
on:
  push:
    branches: [stable]
```

Сборка кандидата использует коммит из события push, версию из workspace и
закреплённый BlazeCore. Пакет без production-подписи сохраняется в артефактах
GitHub Actions по SHA коммита. Production-подпись и публикация остаются этапами
выпуска по тегу `vX.Y`, поставленному на выбранный коммит ветки `stable`.

Текущий `-Stable` требует точного тега. При подключении CI нужно добавить путь
упаковки кандидата из ветки и сохранить проверку тега в выпуске. Триггер выше
пока документирован и в действующем workflow не включён.

## Команды и gate

`scripts/verify.ps1` выполняет архитектуру, format, Clippy, type-check, tests
и release-build Blazer для Windows MSVC со всеми режимами запуска.
Параметр `-Stage` выбирает
этап `Architecture`, `Format`, `Lint`, `Check`, `Test` или `Build`.
Локальный пакет Blazer создаёт
[`scripts/build-windows.ps1`](../scripts/build-windows.ps1).
`cargo lint` и `cargo typecheck` — короткие host-native команды.

Для разработки используйте обычный Debug и постоянную папку
`dist/windows/client`. Указывайте
`-Configuration Release` для оптимизированного пакета. Оба профиля
переиспользуют общую папку `target` с отдельными кешами профилей и целей.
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
`.githooks/pre-push` должен быть executable и запускать тот же local gate.
Ошибка блокирует push; не использовать `--no-verify`.
Credentials/подписки/ключи не должны попадать в Git, логи или артефакты.

GUI/runtime и performance evidence собираются отдельно от build/test.
Методика измерений: [performance](performance.md). Не называть заглушку
Normalizer/Engine реализованным importer или VPN и не выдавать parity,
мобильную поддержку либо экономию энергии без отдельных доказательств.
