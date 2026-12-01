# Приватная подписка V2DPI

Если у вас уже есть совместимый Worker, откройте «Поиск серверов REALITY…» → «Подписка» в V2DPI и введите его HTTPS-адрес, тип хранилища и ключи. Существующая ссылка чтения продолжит работать.

Для нового Worker загрузите [worker.mjs](worker.mjs) как ES module в Cloudflare Workers. Подключите одно хранилище по имени привязки `POOL_KV` (Workers KV) или `POOL` (R2). Для Wrangler есть [пример конфигурации](wrangler.example.jsonc) с привязкой KV.

Сгенерируйте два разных ключа. Следующая команда создаёт один ключ и его хеш, запустите её отдельно для чтения и записи на своём компьютере.

```sh
node --input-type=module -e 'import { randomBytes, createHash } from "node:crypto"; const key = randomBytes(32).toString("base64url"); console.log(key, createHash("sha256").update(key).digest("hex"))'
```

Добавьте хеши в секреты Worker под именами `READ_TOKEN_HASH` и `WRITE_TOKEN_HASH`. В настройках V2DPI укажите сами ключи. Включите публикацию и запустите поиск. Кнопка «Скопировать ссылку подписки» скопирует адрес для VPN-клиента. По этой ссылке можно прочитать конфигурации и данные подключения.

Worker принимает обновления через `PUT /api/snapshot`. `GET /s/<ключ-чтения>` возвращает VLESS-ссылки, по одной на строку. Параметр `?format=base64` включает Base64. Когда срок действия всех проверок истекает, Worker отвечает HTTP 503.
