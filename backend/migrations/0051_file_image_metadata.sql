-- Store post-EXIF image dimensions and compact ~25-byte ThumbHash placeholders
-- on uploaded raster images so chat bubbles lock exact aspect ratios on frame 0
-- and render smooth color-matched blurred backdrops before thumbnails arrive.
ALTER TABLE files
    ADD COLUMN IF NOT EXISTS image_width INTEGER,
    ADD COLUMN IF NOT EXISTS image_height INTEGER,
    ADD COLUMN IF NOT EXISTS thumbhash TEXT;
