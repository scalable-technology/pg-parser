-- The comment blocks the UESCAPE fusion (libpg_query patch 04): UESCAPE is
-- the bare column label "uescape" (M2c-8). Fused, it would be a syntax error.
SELECT U&'x' /* c */ UESCAPE;
