"""Regression checks for the labelled message scorer (no model/network required)."""
from evaluation.messages import mistakes


def test_required_fields_cannot_be_omitted():
    assert "days" in mistakes({"action": "make_plan", "days": 3}, {"action": "make_plan"})


def test_hallucinated_fields_cannot_be_added():
    assert "ingredients" in mistakes({"action": "make_plan"}, {"action": "make_plan", "ingredients": ["fish"]})


def test_correct_action_and_details_pass():
    assert not mistakes({"action": "make_plan", "days": 3}, {"action": "make_plan", "days": 3})
