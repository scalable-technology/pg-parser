-- M2e-9: A cast after a nested XMLEXISTS is no c_expr (the oracle: at ::).
SELECT xmlexists(xmlexists(a passing b)::int passing c);
