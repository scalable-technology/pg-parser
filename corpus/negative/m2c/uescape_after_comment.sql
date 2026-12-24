-- Rejected by libpg_query: the comment blocks the UESCAPE clause (patch 04),
-- so UESCAPE is the bare column label "uescape" and '!' a syntax error.
SELECT U&'x' /* c */ UESCAPE '!'
