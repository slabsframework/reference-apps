-- Idempotent development & demo seed data applied via `slabs db seed` or `slabs dev --ephemeral`.

INSERT OR IGNORE INTO settings (id, site_name, tagline, logo_blob_id, updated_at)
VALUES ('default', 'Beacon Status', 'Live uptime monitoring powered by Slabs.', NULL, '2026-12-04T00:00:00.000000Z');

INSERT OR IGNORE INTO monitors (
    id, name, slug, url, method, expected_status, interval_secs,
    auth_header_enc, heartbeat_secret_enc, position, status,
    last_status_code, last_latency_ms, last_checked_at, consecutive_failures,
    enabled, created_by, created_at, updated_at
) VALUES
(
    'mon_01JBEACON00000000000000001',
    'Slabs Homepage',
    'slabs-homepage',
    'https://slabsframework.github.io/slabs/',
    'GET', 200, 60,
    NULL, NULL, 1.0, 'up',
    200, 84, '2026-12-04T00:00:00.000000Z', 0,
    1, 'usr_seed', '2026-12-04T00:00:00.000000Z', '2026-12-04T00:00:00.000000Z'
),
(
    'mon_01JBEACON00000000000000002',
    'Slabs Docs',
    'slabs-docs',
    'https://slabsframework.github.io/slabs/docs/',
    'GET', 200, 60,
    NULL, NULL, 2.0, 'up',
    200, 96, '2026-12-04T00:00:00.000000Z', 0,
    1, 'usr_seed', '2026-12-04T00:00:00.000000Z', '2026-12-04T00:00:00.000000Z'
),
(
    'mon_01JBEACON00000000000000003',
    'crates.io API',
    'crates-io-api',
    'https://crates.io/api/v1/crates/slabs-framework',
    'GET', 200, 60,
    NULL, NULL, 3.0, 'up',
    200, 142, '2026-12-04T00:00:00.000000Z', 0,
    1, 'usr_seed', '2026-12-04T00:00:00.000000Z', '2026-12-04T00:00:00.000000Z'
);
