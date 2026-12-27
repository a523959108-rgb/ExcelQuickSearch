-- Same location and layout for a snapshot p and an indexed row a.
-- Visible captures store masked values. Apply the current sheet's mask
-- just as in result::mask_hidden, including after a visibility change.
p.path_key = a.path_key AND p.sheet_name = a.sheet_name AND p.block_key = a.block_key
AND p.excel_row_num = a.excel_row_num AND p.first_column_num = a.first_column_num
AND p.schema_hash = a.schema_hash
AND CASE WHEN json_extract(p.cell_meta_json, '$.visibleOnly') = 1 THEN
    NOT coalesce(json_extract(a.cell_meta_json, '$.hidden'), 0)
    AND NOT coalesce(json_extract(a.cell_meta_json, '$.hiddenSheet'), 0)
    AND CASE WHEN json_array_length(a.cell_meta_json, '$.hiddenCols') > 0 THEN
        NOT EXISTS (
            SELECT 1 FROM json_each(a.values_json) cell
            WHERE (p.values_json ->> cell.key) IS NOT CASE
                WHEN cell.key IN (SELECT value FROM json_each(a.cell_meta_json, '$.hiddenCols'))
                THEN '' ELSE cell.value END
        )
    ELSE p.row_digest = a.row_digest END
ELSE p.row_digest = a.row_digest END
