UPDATE settings
SET site_name = 'Beacon Probes'
WHERE id = 'default' AND site_name IN ('Beacon Status', 'Beacon');

UPDATE organizations
SET name = 'Beacon Probes'
WHERE id = 'org_beacon' AND name = 'Beacon';
