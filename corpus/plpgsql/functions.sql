-- PL/pgSQL functions & DO blocks (Milestone 5)
CREATE OR REPLACE FUNCTION app.clamp_score(p_val INT, p_min INT DEFAULT 0, p_max INT DEFAULT 100)
RETURNS INT
LANGUAGE plpgsql
IMMUTABLE
AS $$
#variable_conflict use_variable
DECLARE
    v_out INT := p_val;
BEGIN
    IF v_out < p_min THEN
        v_out := p_min;
    ELSIF v_out > p_max THEN
        v_out := p_max;
    END IF;
    RETURN v_out;
EXCEPTION
    WHEN others THEN
        RAISE NOTICE 'clamp failed: %', SQLERRM;
        RETURN p_min;
END;
$$;
