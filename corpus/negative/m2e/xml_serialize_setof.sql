-- M2e-9: XMLSERIALIZE takes no SETOF (the oracle: at setof).
SELECT xmlserialize(document a AS setof text);
