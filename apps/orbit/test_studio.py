import unittest
from datetime import datetime
from unittest.mock import Mock, patch

import studio


class StudioTests(unittest.TestCase):
    def setUp(self):
        self.app = Mock(person="ada", zone="Asia/Seoul")
        self.app.config = {
            "zone": self.app.zone,
            "targets": {
                "home": {"owner": "person:ada", "calendar_id": "primary"},
                "team": {"owner": "team:lab", "calendar_id": "shared"},
                "tasks": {"owner": "person:ada", "list_id": "mine"},
            },
        }
        self.app.model_config.return_value = {}
        now = datetime.fromisoformat("2026-12-31T16:00:00+00:00")
        self.enterContext(patch("studio.time.time", return_value=now.timestamp()))

    def draft(self, message, previous=None, team=None):
        return studio.draft(self.app, team, {"message": message, "previous": previous})

    def test_revise_local_interval_without_trusting_prior_action(self):
        first = self.draft("내일 오후 3시부터 4시까지 기획 회의 일정 추가해 줘")
        self.assertEqual(first["targets"], ["home"])
        self.assertEqual(first["write"]["action"]["title"], "기획 회의")
        first["write"]["action"]["verb"] = "cancel"
        first["write"]["name"] = "team"
        revised = self.draft("오후 5시부터 6시까지로 바꿔 줘", first)
        start = int(datetime.fromisoformat("2027-01-02T17:00:00+09:00").timestamp())
        self.assertEqual(
            revised["write"],
            {
                "name": "home",
                "action": {
                    "kind": "event",
                    "verb": "create",
                    "title": "기획 회의",
                    "start": start,
                    "end": start + 3600,
                },
            },
        )
        self.assertIsNone(self.draft("추가는 하지 마", revised)["write"])
        self.app.propose_write.assert_not_called()

    def test_missing_details_and_calendar_choice(self):
        self.app.config["targets"]["work"] = self.app.config["targets"]["home"]
        prior = self.draft("내일 기획 회의 일정 잡아 줘")
        self.assertIsNone(prior["write"])
        chosen = self.draft("work", prior)
        self.assertIsNone(chosen["write"])
        self.assertEqual(self.draft("15:30~16:30", chosen)["write"]["name"], "work")

    def test_scope_permissions_and_model_cannot_add_writes(self):
        self.app.model_config.return_value = {"ai": {"model": "test"}}
        with patch("life_ai._completion", return_value='["reason","propose"]'):
            plan = self.draft("내일 15:00~16:00 팀 일정 추가해 줘", team="lab")
            self.app.model_config.assert_called_once_with("lab")
            self.assertEqual(plan["steps"], ["reason"])
            self.assertEqual(plan["targets"], [])
            self.assertIsNone(plan["write"])
        self.app.guard.side_effect = [None, PermissionError()]
        self.app.model_config.return_value = {}
        self.assertEqual(self.draft("내일 일정 알려 줘")["targets"], [])
        self.app.guard.side_effect = PermissionError()
        with self.assertRaises(PermissionError):
            self.draft("검색해 줘")

    def test_freeform_read_followup(self):
        prior = self.draft("지난주 회의 내용을 정리해 줘")
        revised = self.draft("다음 할 일도 추천해 줘", prior)
        self.assertEqual(revised["steps"], ["reason", "consolidate", "recommend"])
        self.assertIn("지난주 회의", revised["query"])
        removed = self.draft("추천 단계를 빼 줘", revised)
        self.assertEqual(removed["steps"], ["reason", "consolidate"])
        self.assertEqual(self.draft("요약을 제외해 줘", removed)["steps"], ["reason"])
        self.assertIsNone(revised["write"])

    def test_require_unambiguous_time_and_keep_duration(self):
        prior = self.draft("내일 3시부터 한 시간 동안 주간 회의 일정 잡아 줘")
        self.assertIsNone(prior["write"])
        revised = self.draft("오후 3시 반부터 30분 동안", prior)
        action = revised["write"]["action"]
        self.assertEqual(action["end"] - action["start"], 1800)
        self.assertEqual(action["title"], "주간 회의")

    def test_step_edits_keep_reviewed_form_across_midnight_and_respect_deselection(
        self,
    ):
        self.app.config["targets"]["work"] = self.app.config["targets"]["home"]
        prior = self.draft(
            "내일 오후 3시부터 4시까지 home 캘린더에 기획 회의 일정 추가해 줘"
        )
        prior["write"]["name"] = "work"
        prior["write"]["action"]["title"] = "주간 회의"
        with patch("studio.time.time", return_value=prior["write"]["action"]["start"]):
            revised = self.draft("추천 단계 추가해 줘", prior)
        self.assertEqual(revised["write"], prior["write"])
        revised["write"] = None
        removed = self.draft("추천은 필요 없어", revised)
        self.assertEqual(removed["steps"], ["reason"])
        self.assertIsNone(removed["write"])

    def test_change_destination_and_title_without_moving_event(self):
        self.app.config["targets"]["work"] = self.app.config["targets"]["home"]
        prior = self.draft(
            "내일 오후 9시부터 10시까지 home 캘린더에 '앙상블을' 일정 추가해 줘"
        )
        action = prior["write"]["action"]
        self.assertEqual(action["title"], "앙상블을")
        self.assertEqual(
            action["end"],
            datetime.fromisoformat("2027-01-02T22:00:00+09:00").timestamp(),
        )
        moved = self.draft("work 캘린더로 바꿔 줘", prior)
        renamed = self.draft("일정 제목을 주간 회의로 바꿔 줘", moved)
        self.assertEqual(
            renamed["write"],
            {"name": "work", "action": {**action, "title": "주간 회의"}},
        )

    def test_two_possible_starts_are_not_a_range(self):
        self.assertIsNone(
            self.draft("내일 오후 3시나 4시에 기획 회의 일정 잡아 줘")["write"]
        )

    def test_combined_query_and_multiple_calendar_requests(self):
        request = "내일 오후 3시부터 4시까지 기획 회의 일정 추가해 줘"
        plan = self.draft("Atlas 담당자를 확인하고 " + request)
        self.assertEqual(plan["write"]["action"]["title"], "기획 회의")
        self.assertIn("Atlas", plan["query"])
        self.assertIsNone(self.draft(request + "\n" + request)["write"])

    def test_batch_review_and_revision(self):
        plan = self.draft(
            "내일 오후 3시부터 4시까지 기획 회의, 모레 15:00~16:00 독서 일정 추가해 줘"
        )
        self.assertIsNone(plan["write"])
        first, second = plan["writes"]
        self.assertEqual(first["action"]["title"], "기획 회의")
        self.assertEqual(second["action"]["title"], "독서")
        self.assertEqual(second["action"]["start"] - first["action"]["start"], 86400)
        first["action"]["title"] = "새 회의"
        self.assertEqual(
            self.draft("추천 단계 추가해 줘", plan)["writes"], [first, second]
        )
        self.app.propose_write.assert_not_called()

    def test_batch_never_silently_drops_incomplete_or_duplicate_events(self):
        first = "내일 15:00~16:00 회의 일정 추가해 줘"
        for second in (first, "모레 17:00 산책 일정 추가해 줘"):
            plan = self.draft(first + "\n" + second)
            self.assertFalse(plan.get("writes"))
            self.assertIsNone(plan["write"])
            self.assertIn("2번째", plan["reply"])

    def test_same_day_list_and_append_after_manual_edit(self):
        plan = self.draft("내일 09:00~10:00 운동과 13:00~14:00 점심 일정 추가해 줘")
        first, second = plan["writes"]
        self.assertEqual(first["action"]["title"], "운동")
        self.assertEqual(second["action"]["start"] - first["action"]["start"], 14400)
        second["action"]["title"] = "팀 점심"
        revised = self.draft("모레 17:00~18:00 산책 일정 추가해 줘", plan)
        self.assertEqual(revised["writes"][:2], [first, second])
        self.assertEqual(revised["writes"][2]["action"]["title"], "산책")

    def test_batch_limit_and_team_scope(self):
        lines = [f"내일 09:00~10:00 회의 {i} 일정 추가" for i in range(22)]
        valid = "\n".join(lines[:21])
        self.assertEqual(len(self.draft(valid)["writes"]), 21)
        self.assertFalse(self.draft(valid, team="lab").get("writes"))
        overflow = self.draft("\n".join(lines))
        self.assertFalse(overflow.get("writes"))
        self.assertIn("21", overflow["reply"])
