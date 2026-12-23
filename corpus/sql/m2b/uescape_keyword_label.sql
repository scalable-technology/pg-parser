-- The comment blocks the UESCAPE fusion: UESCAPE is the column label
-- "uescape". Unsupported until keyword labels exist; fused, it would be a
-- syntax error (a mismatch).
SELECT U&'x' /* c */ UESCAPE;
