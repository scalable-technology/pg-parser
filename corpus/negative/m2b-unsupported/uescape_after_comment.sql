-- Rejected by libpg_query: the comment blocks the UESCAPE fusion, so UESCAPE
-- is a bare column label and '!' a syntax error. pg-parser has no keyword
-- labels yet, so this is Unsupported (never accepted: that would be fail-open).
SELECT U&'x' /* c */ UESCAPE '!'
