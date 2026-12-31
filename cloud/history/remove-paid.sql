-- Destructive opt-out. Remove the writer before dropping its data.
DROP TRIGGER IF EXISTS record_decision_paid;
DROP TRIGGER IF EXISTS clear_decision_paid;
DROP TABLE IF EXISTS decision_paid;
