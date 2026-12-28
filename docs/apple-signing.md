# Подпись Apple для Nightly и Stable

[Выпуски Blazer](../.github/workflows/releases.yml) выбирают режим по переменным
репозитория в **Settings → Secrets and variables → Actions → Variables**.

| Режим | GitHub Environment | Разрешённый источник | Переменная со значением `true` |
| --- | --- | --- | --- |
| Nightly с сертификатами Apple | `apple-nightly` | ветка `main` | `BLAZER_APPLE_NIGHTLY_SIGNING` |
| Nightly с внутренней подписью | `apple-nightly-local` | ветка `main` | `BLAZER_APPLE_NIGHTLY_SELF_SIGNING` |
| Stable с сертификатами Apple | `apple-stable` | теги `v*`, workflow принимает `vX.Y` | `BLAZER_APPLE_STABLE_SIGNING` |

Если в Nightly включены оба режима, приоритет у сертификатов Apple.
При ошибке подписи CI останавливает выбранный процесс без перехода к другому
режиму. Если обе переменные выключены, Nightly создаёт [архивы без подписи](../README.md#сборка-для-iphone-и-mac).
При выключенной подписи Stable не собирает пакеты Apple.

## Внутренняя подпись Nightly

Этот режим проверяет подпись приложения и вложенных компонентов без профилей
Apple и нотариализации. Самоподписанный сертификат не позволяет установить
IPA на iPhone или активировать VPN-расширение на Mac.

1. В **Settings → Environments** создайте `apple-nightly-local`. В **Deployment
   branches and tags** разрешите только ветку `main`.
2. Для каждой платформы подготовьте самоподписанный сертификат с `CA=false`,
   `digitalSignature` и `Code Signing`. Для Mac укажите CN `Blazer Nightly Internal macOS`,
   для iPhone — `Blazer Nightly Internal iOS`. Экспортируйте каждый сертификат
   с ключом в отдельный защищённый паролем PKCS#12.
3. В этом окружении задайте семь секретов. Возьмите первые три строки
   [таблицы секретов](#2-заполните-github-environments) для обеих платформ
   и добавьте `BLAZER_IOS_ARCHIVE_PASSWORD` для шифрования IPA.
4. Включите `BLAZER_APPLE_NIGHTLY_SELF_SIGNING`, оставив штатную подпись
   выключенной. Для отдельной проверки откройте [Actions → Run workflow](https://github.com/KobaProduction/Blazer/actions/workflows/releases.yml),
   выберите `main` и отметьте `apple-only`. Остальные платформы и публикация
   в GitHub Releases при таком запуске пропускаются.

В разделе **Artifacts** доступны два пакета со сроком хранения 7 дней.

- `Blazer-nightly-macos-tunnel-self-signed-<попытка>` содержит `Blazer-macos-arm64-self-signed.zip`.
- `Blazer-nightly-ios-device-self-signed-<попытка>` содержит `Blazer-ios-arm64-self-signed.ipa.gpg`.

**Переход на сертификаты Apple.** Выполните шаги 1–3 ниже для `apple-nightly`.
Включите `BLAZER_APPLE_NIGHTLY_SIGNING` и выключите
`BLAZER_APPLE_NIGHTLY_SELF_SIGNING`. Запустите проверку с `apple-only`
и убедитесь, что получены пакеты из шага 4.

## 1. Получите сертификаты и профили

Повторите шаги отдельно для каждого канала. В [Apple Developer](https://developer.apple.com/account/resources/certificates/list)
создайте **Developer ID Application** для Mac и **Apple Distribution** для iPhone.
Загрузите соответствующий запрос `.certSigningRequest` (CSR в формате PKCS#10)
и скачайте выданный `.cer`. Сохраните связь между каналом, платформой, запросом и исходным ключом
`.encrypted.pem` (PKCS#8). Исходный PEM и его пароль не загружайте в GitHub.

Для каждой из четырёх пар в отдельном закрытом каталоге вне Git подставьте
имена файлов в команды OpenSSL 3. Введите пароль исходного ключа, затем
дважды новый случайный пароль экспорта `.p12`, отдельный для каждой пары.
При несовпадении ключа и сертификата экспорт прервётся.

```sh
umask 077
openssl x509 -inform DER -in issued.cer -out issued.pem
openssl x509 -in issued.pem -noout -subject -dates -fingerprint -sha1
openssl pkcs12 -export -in issued.pem -inkey original.encrypted.pem -out signing.p12
```

Сверьте тип сертификата, команду Apple и срок действия. Для `SIGN_IDENTITY`
скопируйте только 40 шестнадцатеричных цифр SHA-1 без двоеточий, в верхнем
регистре. На Mac проверьте импорт в Связку ключей и наличие отпечатка
в `security find-identity -v -p codesigning`. Если `security import` не принимает
формат OpenSSL 3, импортируйте исходный ключ и `.cer` в Связку ключей
и экспортируйте сертификат вместе с закрытым ключом как защищённый `.p12`.
В таком случае используйте этот файл и пароль последнего экспорта.

В **Identifiers** настройте явные App ID, затем в **Profiles** создайте по два
профиля на платформу с её сертификатом текущего канала и одной командой Apple.
У приложения на обеих платформах ID `com.kobaproduction.blazer`.

| Платформа и тип профиля | ID расширения | Права и устройства |
| --- | --- | --- |
| macOS, Developer ID | `com.kobaproduction.blazer.packet-tunnel` | В обоих профилях Network Extensions с `packet-tunnel-provider-systemextension`. Для приложения также System Extension с `com.apple.developer.system-extension.install=true`. |
| iOS, Ad Hoc | `com.kobaproduction.blazer.tunnel` | В обоих профилях `packet-tunnel-provider`, доступ к Keychain и `get-task-allow=false`. Зарегистрируйте iPhone в **Devices** и выберите его в обоих профилях. |

Для нотариализации Mac в **App Store Connect → Users and Access → Integrations →
App Store Connect API** создайте командный ключ с доступом к нотариализации.
Скачайте `.p8` при создании и сохраните Key ID и Issuer ID.

## 2. Заполните GitHub Environments

В **Settings → Environments** создайте `apple-nightly` или `apple-stable` и ограничьте
ветки и теги через **Deployment branches and tags**. В каждом окружении
создайте **Environment secrets** с одинаковыми именами и значениями своего канала.
Храните ключи, пароли и профили вне файлов репозитория, включая YAML.
Base64 — способ кодирования. Защиту значений в CI обеспечивает GitHub Secrets.

| macOS | iOS | Что передать |
| --- | --- | --- |
| `BLAZER_MACOS_P12_BASE64` | `BLAZER_IOS_P12_BASE64` | Файл `.p12` в Base64 |
| `BLAZER_MACOS_P12_PASSWORD` | `BLAZER_IOS_P12_PASSWORD` | Пароль экспорта `.p12` |
| `BLAZER_MACOS_SIGN_IDENTITY` | `BLAZER_IOS_SIGN_IDENTITY` | Отпечаток SHA-1 сертификата |
| `BLAZER_MACOS_APP_PROFILE_BASE64` | `BLAZER_IOS_APP_PROFILE_BASE64` | Профиль приложения в Base64 |
| `BLAZER_MACOS_TUNNEL_PROFILE_BASE64` | `BLAZER_IOS_TUNNEL_PROFILE_BASE64` | Профиль расширения в Base64 |

Добавьте `BLAZER_NOTARY_KEY_BASE64` (файл `.p8` в Base64),
`BLAZER_NOTARY_KEY_ID` и `BLAZER_NOTARY_ISSUER_ID` (текст).
Для `BLAZER_IOS_ARCHIVE_PASSWORD` сгенерируйте в менеджере паролей отдельный
пароль GnuPG для каждого канала. Используйте минимум 24 случайных печатных
ASCII-символа без пробелов и переносов строк. Пароли PEM и `.p12` для этого
не подходят.

Кодируйте исходные файлы в одну строку без вывода в терминал. Пример для
GitHub CLI на Mac после проверки учётной записи, репозитория и окружения.
Подставьте имя секрета, файл и окружение нужного канала. Не включайте
трассировку команд. Для текстовых значений используйте запрос `gh secret set`.

```sh
encoded=$(openssl base64 -A -in signing.p12)
if [ -n "$encoded" ]
then
  printf '%s' "$encoded" | gh secret set BLAZER_MACOS_P12_BASE64 --repo KobaProduction/Blazer --env apple-nightly
  gh secret set BLAZER_MACOS_P12_PASSWORD --repo KobaProduction/Blazer --env apple-nightly
fi
unset encoded
```

## 3. Проверьте и включите канал

Из корня Blazer запустите проверки на тестовых данных без секретов.

```sh
python3 -B scripts/test-apple-package.py
python3 -B scripts/test-apple-signing.py
```

На Mac [проверка без подписи](../README.md#сборка-для-iphone-и-mac) собирает
`Blazer.app` и расширение с соседним BlazeCore. Режим `--unsigned-check`
не создаёт установочный IPA и не проверяет подпись, нотариализацию или VPN.

Когда готовы обе платформы, в **Settings → Secrets and variables → Actions →
Variables** задайте переменной штатной подписи нужного канала `true`.
Пустое значение и `false` отключают этот режим. Другие значения вызывают ошибку.
Сборка запускается при push в соответствующую ветку или тег либо вручную на том же источнике
после предварительных проверок. Версия берётся из `Cargo.toml` для Nightly
и из тега для Stable, номер сборки задаёт `github.run_number`.

При включённой подписи [выпуск Apple](../.github/workflows/apple-release.yml)
требует подписать обе платформы. При ошибке автоматического перехода
к неподписанным сборкам нет. Каждое задание выполняется на чистом Mac. Секреты
доступны только отдельным заданиям подписи в необходимом им объёме.

- **macOS, четыре задания.** Сборка ядра, подпись CLI BlazeCore, сборка
  приложения со встроенным SHA-256 подписанного CLI, подпись и нотариализация приложения.
- **iOS, два задания.** Сборка приложения с расширением, затем подпись
  и шифрование IPA.

## 4. Скачайте пакеты с сертификатами Apple

Откройте [Actions → запуск выпуска → Artifacts](https://github.com/KobaProduction/Blazer/actions/workflows/releases.yml).
Подставьте `nightly` или `stable` и номер попытки запуска. Распакуйте внешний архив Actions.

- `Blazer-<канал>-macos-tunnel-<попытка>` содержит нотариализованный `Blazer-macos-arm64.zip`.
- `Blazer-<канал>-ios-device-<попытка>` содержит зашифрованный `Blazer-ios-arm64.ipa.gpg`.

Готовые пакеты хранятся 7 дней для Nightly и 30 дней для Stable.
Для повтора неудачных заданий Actions сохраняет на 7 дней ядро Mac,
подписанный CLI до нотариализации и архивы приложений до подписи.
Эти промежуточные артефакты видны публично и не содержат профилей.
Для установки используйте итоговые пакеты выше.

Публичный манифест GitHub Releases по-прежнему описывает четыре пакета.
Для доступа к IPA получите пароль у владельца через защищённый канал
и введите его в диалоге GnuPG. Запустите расшифровку в закрытом каталоге с файлом `.ipa.gpg`.

```sh
umask 077
gpg --output Blazer.ipa --decrypt Blazer-ios-arm64.ipa.gpg
```

[Установить IPA через Xcode](../README.md#сборка-для-iphone-и-mac) можно
только на заранее зарегистрированный iPhone, включённый в оба профиля Ad Hoc.
Для нового устройства перевыпустите оба профиля, обновите секреты и соберите
IPA заново. Не публикуйте расшифрованный IPA
или профили с идентификаторами устройств. Для тестирования на Mac следуйте
[инструкции по активации расширения](platforms.md#сборки-apple).
