-- M2e-9: the XML functions of func_expr_common_subexpr (XMLCONCAT,
-- XMLELEMENT, XMLEXISTS, XMLFOREST, XMLPARSE, XMLPI, XMLROOT, XMLSERIALIZE).
-- Every unit is accepted by the oracle and parses to the same tree.
SELECT xmlconcat(a), xmlconcat(a, 1, 'x'), XMLCONCAT(xmlconcat(a), b);
SELECT xmlelement(name a), xmlelement(name "A b"), xmlelement(name select);
SELECT xmlelement(name a, b), xmlelement(name a, b, 1, 'x');
SELECT xmlelement(name a, xmlattributes(b)), xmlelement(name a, xmlattributes(b AS c, 1, d AS select));
SELECT xmlelement(name a, xmlattributes(b AS "C"), c, xmlelement(name d));
SELECT xmlelement(name a, xmlattributes), xmlelement(name a, xmlattributes(b), xmlattributes);
SELECT xmlforest(a), xmlforest(a, b AS c, 1 AS d), xmlforest((a) AS b, -c, xmlattributes);
SELECT xmlparse(document a), xmlparse(content a), xmlparse(document document);
SELECT xmlparse(content a preserve whitespace), xmlparse(document a strip whitespace);
SELECT xmlpi(name a), xmlpi(name a, b), xmlpi(name "x", 'y' || z);
SELECT xmlroot(a, version b), xmlroot(a, version no value), xmlroot(a, version no), xmlroot(a, version no + 1);
SELECT xmlroot(a, version '1', standalone yes), xmlroot(a, version '1', standalone no), xmlroot(a, version no value, standalone no value);
SELECT xmlserialize(document a as text), xmlserialize(content a as varchar(3) indent);
SELECT xmlserialize(content a as text no indent), xmlserialize(document a as a.b(1, c));
SELECT xmlserialize(document a as double precision), xmlserialize(document a as character varying(3) no indent);
SELECT xmlserialize(document a as time(1) with time zone), xmlserialize(document a as interval day to second(3) indent);
SELECT xmlserialize(document a as json), xmlserialize(document a as float(3)), xmlserialize(document a as bit varying(3));
SELECT xmlserialize(document a as "T"(a)), xmlserialize(document a as interval(3)), xmlserialize(document a as left);
SELECT xmlexists('x' passing b), xmlexists('x' passing by ref b), xmlexists('x' passing b by value);
SELECT xmlexists('x' passing by value b by ref), xmlexists(by passing by by ref), xmlexists(a passing by);
SELECT xmlexists((a::text) passing (b::xml)), xmlexists(int '1' passing f(b)), xmlexists(a[1] passing b.c);
SELECT xmlexists(case when a then b end passing row(c)), xmlexists(cast(a as xml) passing array[b]);
SELECT xmlexists($1 passing $2), xmlexists(xmlconcat(a) passing xmlelement(name b)), xmlexists(a passing (select 1));
-- What may follow, and where each may be.
SELECT xmlconcat(a)::text, xmlserialize(document a as text)::text, xmlexists(a passing b)::int;
SELECT xmlparse(document a)::xml is not document, xmlconcat(a) is document, xmlexists(a passing b) by;
SELECT a BETWEEN xmlconcat(b) AND c, a BETWEEN xmlelement(name b, xmlattributes(c)) AND d;
SELECT a BETWEEN xmlforest(b) AND c, a BETWEEN - xmlparse(content b) AND c, a BETWEEN b + xmlpi(name b) AND c;
SELECT a BETWEEN xmlroot(b, version c) AND d, a BETWEEN xmlserialize(content b as text) AND c;
SELECT a BETWEEN xmlexists(b passing c) AND d, xmlelement(name a) between xmlpi(name b) and xmlconcat(c);
SELECT xmlconcat(a) + 1, f(xmlforest(a)), (xmlconcat(a)), xmlconcat, xmlconcat.a, xmlelement;
SELECT xmlexists(case when a::int then b::text end passing c), xmlexists(a passing array[b::int]);
SELECT xmlexists(a passing f(b::int) filter (where c::bool)), xmlexists(a passing (select b::int));
