-- Where a photo was taken, and the city (its number at GeoNames) that lies there.
ALTER TABLE media_assets ADD COLUMN latitude REAL;
ALTER TABLE media_assets ADD COLUMN longitude REAL;
ALTER TABLE media_assets ADD COLUMN place INTEGER;
ALTER TABLE trash_media_assets ADD COLUMN latitude REAL;
ALTER TABLE trash_media_assets ADD COLUMN longitude REAL;
ALTER TABLE trash_media_assets ADD COLUMN place INTEGER;
CREATE INDEX media_assets_place_idx ON media_assets(scope,place) WHERE place IS NOT NULL;
-- Read every photo once more. The date that is known stays.
UPDATE media_assets SET dated=0 WHERE dated=1;
DELETE FROM catalog_consumers WHERE consumer='media';
