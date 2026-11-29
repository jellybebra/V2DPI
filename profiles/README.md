# Профили V2DPI

Каждый файл содержит один профиль. В окне «Профили» создайте копию, откройте её редактор, нажмите «Открыть файл…» и «Проверить и применить». Для маршрутов через VLESS используется сервер, выбранный в приложении.

| Профиль | Особенность |
| --- | --- |
| [Всё, кроме РФ → VLESS](all-except-ru-vless.json) | Домены `.ru` и `.рф`, российские IPv4-адреса и локальные сети идут напрямую. Остальной IPv4-трафик идёт через выбранный VLESS-сервер. |
| [По умолчанию](default.json) | Прямой маршрут для статики GitHub. |
| [githubassets → VLESS](github-assets-vless.json) | Статика GitHub идёт через VLESS, включён быстрый повтор TCP-подключения к VLESS-серверу. |
| [githubassets → VLESS — YouTube VLESS](youtube-vless.json) | YouTube и видеосерверы идут через VLESS. |
| [githubassets → VLESS — YouTube TCP, короткое окно](youtube-short-window.json) | Прямой YouTube по TCP с малым начальным окном. |
| [githubassets → VLESS — YouTube автокэш](youtube-autocache.json) | Прямой YouTube с запоминанием имён видеосерверов для следующих TCP-подключений. |
| [githubassets → VLESS — YouTube без местных кэшей (DNS и TCP)](youtube-skip-local-caches.json) | Прямой YouTube с исключением четырёх групп кэшей по DNS и имени в TCP-соединении. Для Twitch запросы к `usher.ttvnw.net` и `gql.twitch.tv` идут через VLESS, остальные домены Twitch из списка идут напрямую. |
| [githubassets → VLESS — YouTube без местных кэшей, кроме 3ggl (DNS и TCP)](youtube-3ggl-direct.json) | Разрешает кэш `gvnuxaxjvh-3ggl` и направляет HTTPS к нему по прямому TCP. Для трёх остальных групп сохраняются ограничения DNS и TCP. |

Пять вариантов для YouTube наследуют настройки профиля «githubassets → VLESS». Для вариантов с автокэшем и исключением местных кэшей нужна сборка с поддержкой `--wssize-ramp` и `youtubeStartupRetry`. [V2DPI для macOS и Windows](../README.md)

В семи профилях со стратегиями DPI Discord и X используют прямой HTTPS со стратегией Flowseal `general`. Для собственного профиля скопируйте два соседних блока из `dpiArguments` перед общим TCP-правилом Cloudflare. Первый пропускает голосовой WebSocket `discord.media` на назначенном сервером порту, второй задаёт для веб-трафика `--dpi-desync-split-seqovl=568` и шаблон `tls_clienthello_4pda_to.bin`. Готовые профили используют обычные адреса Discord из DNS. [Пример профиля](default.json)

В профиле «Всё, кроме РФ → VLESS» российские подсети взяты из снимка GeoIP на 25 ноября 2026 года. Диапазоны встроены в JSON. Для обновления списка потребуется обновить профиль. Публичный IPv6 блокируется по обычным правилам V2DPI. [Источник диапазонов SagerNet](https://github.com/SagerNet/sing-geoip/blob/rule-set/geoip-ru.srs)
