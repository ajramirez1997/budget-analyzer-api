-- The time crate serialized extracted dates as [year, day-of-year] arrays.
-- Convert them to YYYY-MM-DD strings so the UI renders real dates.

UPDATE receipts
SET extracted_data = jsonb_set(
    extracted_data,
    '{date}',
    to_jsonb(to_char(
        make_date((extracted_data -> 'date' ->> 0)::int, 1, 1)
            + ((extracted_data -> 'date' ->> 1)::int - 1),
        'YYYY-MM-DD'
    ))
)
WHERE jsonb_typeof(extracted_data -> 'date') = 'array'
  AND jsonb_array_length(extracted_data -> 'date') = 2
  AND jsonb_typeof(extracted_data -> 'date' -> 0) = 'number'
  AND jsonb_typeof(extracted_data -> 'date' -> 1) = 'number';
