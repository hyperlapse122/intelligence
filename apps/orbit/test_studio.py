import unittest
from datetime import datetime
from unittest.mock import Mock, patch

import studio


class StudioTests(unittest.TestCase):
    def setUp(self):
        self.app = Mock(person="ada", zone="Asia/Seoul")
        self.app.config = {
            "person": "ada",
            "teams": {"lab": {"members": ["ada"]}},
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
        self.assertIsNone(self.draft("일정 추가하지 마세요", revised)["write"])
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

    def test_reviewed_seconds_and_fresh_request_after_deselection(self):
        prior = self.draft("내일 09:00~10:00 운동 일정 추가해 줘")
        event = prior["write"]["action"]
        event["start"] += 42
        event["end"] += 53
        moved = self.draft("모레로 바꿔 줘", prior)
        for key in ("start", "end"):
            self.assertEqual(moved["write"]["action"][key], event[key] + 86400)
        self.assertIn("09:00:42", moved["reply"])
        self.assertIn("10:00:53", moved["reply"])
        prior["write"] = None
        self.assertIsNone(self.draft("모레로 바꿔 줘", prior)["write"])
        fresh = self.draft("모레 13:00~14:00 수영 일정 추가해 줘", prior)
        self.assertEqual(fresh["write"]["action"]["title"], "수영")

    def test_clarify_unsupported_clock(self):
        for suffix in ("Z", " UTC", ":30"):
            rejected = self.draft(
                f"내일 09:00{suffix}부터 30분 동안 운동 일정 추가해 줘"
            )
            full = "내일 18:00부터 30분 동안 운동 일정 추가해 줘"
            expected = self.draft(full)["write"]
            self.assertIsNotNone(expected)
            for message in (full, "18:00부터 30분 동안"):
                self.assertEqual(self.draft(message, rejected)["write"], expected)

    def test_shift_overnight_draft(self):
        prior = self.draft("내일 23:30부터 두 시간 동안 운동 일정 추가해 줘")
        moved = self.draft("모레로 바꿔 줘", prior)
        for key in ("start", "end"):
            self.assertEqual(
                moved["write"]["action"][key], prior["write"]["action"][key] + 86400
            )

    def test_unsupported_zone_around_range(self):
        expected = self.draft("내일 11:00~12:00 운동 일정 추가해 줘")["write"]
        for clocks in (
            "UTC 09:00~10:00",
            "미국 동부시간 09:00~10:00",
            "09:00~10:00 미국 동부 표준시",
            "09:00~10:00 (태평양 표준시)",
            "한국 표준시 기준으로 09:00~10:00",
            "미국 동부 일광 절약 시간 09:00~10:00",
            "오후 3시부터 오후 4시까지 (뉴욕 시간)",
            "오후 3시부터 오후 4시까지 한국 시간",
            "09:00~10:00 (시카고 시간)",
            "09:00~10:00 싱가포르 시간",
            "09:00~10:00 뉴질랜드 웰링턴 시간",
            "09:00~10:00 인도 표준시",
            "오슬로 현지 시각 09:00~10:00",
            "09:00~10:00까지 UTC",
            "09:00~10:00 -05:00",
            "09:00~10:00까지 +0900",
            "09:00~10:00까지 -0500",
            "09:00~10:00 (-0500)",
            "09:00~10:00 (+09:00)",
            "09:00~10:00 (−05)",
        ):
            previous = self.draft(f"내일 {clocks} 운동 일정 추가해 줘")
            self.assertIsNone(previous["write"])
            self.assertEqual(self.draft("11:00~12:00", previous)["write"], expected)

    def test_correct_named_zone_and_offset_as_one_unit(self):
        expected = self.draft("내일 11:00~12:00 운동 일정 추가해 줘")["write"]
        for suffix in (
            " (UTC)",
            " (PST)",
            " pm",
            " Pm",
            " p.m.",
            " a.m",
            " HST",
            " EET",
            " (IST)",
            " (ist)",
            " ( EeT )",
            " (hst)",
            " UTC+09:00",
            " UTC-05:00",
            " UTC+9",
            " (GMT+9)",
        ):
            rejected = self.draft(f"내일 09:00~10:00{suffix} 운동 일정 추가해 줘")
            self.assertIsNone(rejected["write"])
            self.assertEqual(self.draft("11:00~12:00", rejected)["write"], expected)

    def test_joined_dates_never_choose_the_later_day_implicitly(self):
        expected = self.draft("1월 7일에 17:00~18:00 운동 일정 추가해 줘")["write"]
        for joined in (
            "1월 5일~7일",
            "1월 5일〜7일",
            "1월 5일∼7일",
            "내일~모레 사이에",
            "1월 5일 또는 7일 중 편한 날",
            "1월 5일 또는 7일 중 아무 날이나",
            "1월 5일부터 7일까지 중 하루",
            "1월 5일 또는 7일 중 편한 하루에",
            "1월 5일 - 7일",
            "1월 5일부터 7일",
            "1월 5일에서 1월 7일",
            "1월 5일(화) 또는 7일(목)",
            "내일~모레",
            "1월 5일 또는 6일",
            "내일이거나 모레",
            "내일부터 모레까지",
            "1월 5일부터 6일까지",
            "내일 / 모레",
            "내일 또는모레",
            "내일 또는 모레 중 가능한 날",
            "내일이랑 모레",
            "1월 5일이랑 1월 6일",
            "내일과 모레",
            "오늘하고 내일",
            "내일, 모레",
        ):
            plan = self.draft(f"{joined} 13:00~14:00 운동 일정 추가해 줘")
            self.assertIsNone(plan["write"])
            self.assertEqual(
                self.draft("1월 7일에 17:00~18:00", plan)["write"], expected
            )

    def test_shared_clock_choices_are_not_implicit_time_selections(self):
        direct = self.draft("모레 13:00~14:00 운동 일정 추가해 줘")["write"]
        single = self.draft("내일 또는 모레 13:00~14:00 운동 일정 추가해 줘")
        self.assertEqual(self.draft("모레", single)["write"], direct)
        for choices in (
            "내일 또는 모레 13:00~14:00 또는 15:00~16:00",
            "내일 오전 9시부터 1시간 동안 또는 모레 오후 2시부터 1시간 동안",
            "내일 13:00부터 1시간 또는 모레 14:00부터 1시간",
            "내일 09:00~10:00 (KST) 또는 모레 10:00~11:00 (KST)",
            "내일 09:00~10:00 혹은 모레 10:00~11:00 둘 중 하나",
            "내일 오전 9시에서 10시 또는 모레 오전 11시에서 12시",
        ):
            pending = self.draft(f"{choices} 운동 일정 추가해 줘")
            self.assertIsNone(self.draft("모레", pending)["write"])
            self.assertEqual(self.draft("모레 13:00~14:00", pending)["write"], direct)

    def test_corrected_duration_cannot_consume_an_adjacent_numeric_title(self):
        pending = self.draft("내일이나 모레 오후 3시부터 1시간 동안 1시간 운동 일정 추가해 줘")
        self.assertIsNone(pending["write"])
        direct = self.draft("내일 15:00~16:00 1시간 운동 일정 추가해 줘")
        self.assertEqual(direct["write"]["action"]["title"], "1시간 운동")
        self.assertEqual(self.draft("내일 15:00~16:00", pending)["write"], direct["write"])

    def test_replaced_clock_preserves_only_title_words(self):
        for clock in (
            "오후 3시에서 4시까지",
            "오후 3시부터 1시간",
            "15:00부터 30분간",
            "오후 3시부터 한 시간 반 동안",
            "오후 3시부터 1시간 30분간",
            "오후 3시 또는 4시",
            "오후 3시와 4시",
        ):
            for title in ("운동", "서울에서 운동", "1시간 운동"):
                with self.subTest(clock=clock, title=title):
                    pending = self.draft(f"내일 {clock} {title} 일정 추가해 줘")
                    self.assertIsNone(pending["write"])
                    direct = self.draft(f"내일 15:00~16:00 {title} 일정 추가해 줘")
                    self.assertEqual(
                        self.draft("15:00~16:00", pending)["write"], direct["write"]
                    )

    def test_shared_date_consumes_whole_slot_before_duration_parsing(self):
        direct = self.draft("모레 13:00~14:00 운동 일정 추가해 줘")["write"]
        self.assertIsNotNone(direct)
        for choices in (
            "09:00~10:00 또는 13:00~14:00 중 하나",
            "09:00부터 1시간 동안 또는 14:00~15:00 둘 중 편한 시간에",
            "09:00부터 1시간 동안 또는 14:00~15:00",
            "09:00~10:00 또는 14:00부터 1시간 동안",
            "09:00부터 1시간 동안 또는 14:00부터 2시간 동안",
            "09:00부터 1시간 또는 14:00부터 2시간",
            "09:00부터 1시간 동안 또는 2시간 동안",
        ):
            with self.subTest(choices=choices):
                pending = self.draft(f"내일 {choices} 운동 일정 추가해 줘")
                self.assertIsNone(pending["write"])
                self.assertEqual(self.draft("모레 13:00~14:00", pending)["write"], direct)

    def test_relative_year_is_resolved_before_weekday_and_title(self):
        for word, year in (("작년", 2026), ("올해", 2027), ("내년", 2028), ("내후년", 2029)):
            with self.subTest(word=word):
                rest = " 1월 2일 09:00~10:00 운동 일정 추가해 줘"
                explicit = self.draft(f"{year}년" + rest)["write"]
                self.assertIsNotNone(explicit)
                self.assertEqual(self.draft(word + rest)["write"], explicit)
        self.assertIsNone(self.draft("내년 1월 2일(토) 09:00~10:00 운동 일정 추가해 줘")["write"])
        self.assertIsNotNone(self.draft("내년 1월 2일 ( 일 ) 09:00~10:00 운동 일정 추가해 줘")["write"])

    def test_qualified_year_does_not_fall_back_to_current_year(self):
        rest = " 09:00~10:00 운동 일정 추가해 줘"
        expected = self.draft("2028년 1월 2일" + rest)["write"]
        for year in ("내년도", "내년에", "다음해", "다음 해", "내년 초", "2028년도"):
            with self.subTest(year=year):
                prefix = year + " 1월 2일"
                self.assertEqual(self.draft(prefix + "(일)" + rest)["write"], expected)
                self.assertIsNone(self.draft(prefix + "(토)" + rest)["write"])

    def test_month_day_answer_keeps_the_year_shared_by_choices(self):
        rest = " 09:00~10:00 운동 일정 추가해 줘"
        first = self.draft("내년 1월 2일 또는 3일" + rest)
        for answer in ("1월 3일", "1월 3일(월)", "2028년 1월 3일"):
            picked = self.draft(answer + "로 바꿔 줘", first)
            self.assertEqual(picked["write"], self.draft("2028년 1월 3일" + rest)["write"])
        self.assertIsNone(self.draft("1월 3일(일)로 바꿔 줘", first)["write"])
        self.assertIsNone(self.draft("09:00~10:00", first)["write"])

    def test_month_day_correction_uses_reviewed_or_matching_year(self):
        rest = " 09:00~10:00 운동 일정 추가해 줘"
        expected = self.draft("2028년 1월 3일" + rest)["write"]
        for dates in ("내년 1월 2일", "2028년의 1월 2일", "내년 1월 2일 또는 내년 1월 3일",
                      "2028-01-02 또는 2028-01-03", "2027-12-31 또는 2028-01-03"):
            first = self.draft(dates + rest)
            for answer in ("1월 3일", "1월 3일(월)", "3일", "3일(월)"):
                with self.subTest(dates=dates, answer=answer):
                    self.assertEqual(self.draft(answer + "로 바꿔 줘", first)["write"], expected)
        mixed = self.draft("2027-01-03 또는 2028-01-03" + rest)
        self.assertIsNone(self.draft("1월 3일로 바꿔 줘", mixed)["write"])
        self.assertEqual(self.draft("2028-01-03", mixed)["write"], expected)

    def test_relative_day_does_not_lend_its_year_to_a_separate_date(self):
        now = datetime.fromisoformat("2027-12-31T10:00:00+09:00")
        rest = " 17:00~18:00 운동 일정 추가해 줘"
        with patch("studio.time.time", return_value=now.timestamp()):
            first = self.draft("내일 또는 12월 31일" + rest)
            reply = self.draft("12월 31일로 바꿔 줘", first)
            self.assertEqual(reply["write"], self.draft("2027-12-31" + rest)["write"])

    def test_partial_calendar_requests_keep_the_pending_year(self):
        expected = self.draft("2028-01-03 13:00~14:00 운동 일정 추가해 줘")["write"]
        for when in ("내년 1월 2일", "내년 1월 2일(월) 13:00~14:00"):
            first = self.draft(when + " 운동 일정 추가해 줘")
            for answer in ("1월 3일", "3일", "1월 3일(월)"):
                with self.subTest(when=when, answer=answer):
                    self.assertEqual(self.draft(answer + " 13:00~14:00", first)["write"], expected)

    def test_date_clarification_targets_the_new_append(self):
        first = self.draft("내일 13:00~14:00 독서 일정 추가해 줘")
        for when in ("내년 1월 2일 또는 3일", "내년 1월 2일(월) 09:00~10:00"):
            pending = self.draft(when + " 운동 일정 추가해 줘", first)
            self.assertFalse(pending.get("keep_editor"))
            self.assertEqual(pending["write"], first["write"])
            reply = self.draft("1월 3일 13:00~14:00", pending)
            self.assertEqual(reply["writes"], [
                first["write"], self.draft("2028-01-03 13:00~14:00 운동 일정 추가해 줘")["write"]
            ])

    def test_shorthand_options_participate_in_date_disambiguation(self):
        rest = " 09:00~10:00 운동 일정 추가해 줘"
        for other, answer in (("2월 3일", "3일"), ("내후년 1월 3일", "1월 3일")):
            initial = self.draft("내년 1월 2일, 3일 또는 " + other + rest)
            self.assertIsNone(self.draft(answer, initial)["write"])
            self.assertEqual(self.draft("2028-01-03", initial)["write"],
                             self.draft("2028-01-03" + rest)["write"])

    def test_iso_and_korean_year_qualify_the_same_followup(self):
        rest = " 09:00~10:00 운동 일정 추가해 줘"
        expected = self.draft("2028-01-03" + rest)["write"]
        for date in ("2028-01-02", "2028년 1월 2일", "내년 1월 2일(일요일)"):
            first = self.draft(date + " 또는 1월 3일" + rest)
            for answer in ("1월 3일", "3일로 해 줘", "1월 3일로 해 줘"):
                with self.subTest(date=date, answer=answer):
                    self.assertEqual(self.draft(answer, first)["write"], expected)

    def test_date_list_clarification_targets_new_meeting_only(self):
        first = self.draft("내일 09:00~10:00 운동 일정 추가해 줘")
        expected = self.draft("1월 9일 15:00~16:00 회의 일정 추가해 줘")["write"]
        for dates in ("1월 8일, 9일, 10일", "1월 8일과 9일", "모레 또는 다음 주 월요일"):
            with self.subTest(dates=dates):
                pending = self.draft(dates + " 회의 일정 추가해 줘", first)
                self.assertTrue(pending.get("pending_event"))
                timed = self.draft("15:00~16:00", pending)
                self.assertTrue(timed.get("pending_event"))
                final = self.draft("1월 9일 15:00~16:00", pending)
                self.assertEqual(final["writes"], [first["write"], expected])

    def test_ambiguous_replacement_never_inherits_a_rejected_day(self):
        first = self.draft("내일 09:00~10:00 운동 일정 추가해 줘")
        for phrase in ("내일이 아니라 주중에", "내일 대신 평일에", "내일 대신 휴가 마지막 날"):
            with self.subTest(phrase=phrase):
                self.assertIsNone(self.draft(phrase + " 15:00~16:00 회의 일정 추가해 줘")["write"])
                pending = self.draft(phrase + " 회의 일정 추가해 줘", first)
                timed = self.draft("15:00~16:00", pending)
                self.assertEqual(timed["write"], first["write"])
                self.assertTrue(timed.get("pending_event"))
                request = "모레 15:00~16:00 회의 일정 추가해 줘"
                self.assertEqual(
                    self.draft(request, timed)["writes"],
                    [first["write"], self.draft(request)["write"]],
                )

    def test_unknown_replacement_does_not_retarget_next_time(self):
        first = self.draft("내일 09:00~10:00 운동 일정 추가해 줘")
        pending = self.draft("내일 말고 휴가 마지막 날 회의 일정 추가해 줘", first)
        timed = self.draft("모레 15:00~16:00", pending)
        self.assertEqual(timed["write"], first["write"])
        self.assertTrue(timed.get("pending_event"))

    def test_rejected_append_keeps_reviewed_event_and_replaces_whole_choice(self):
        first = self.draft("내일 09:00~10:00 운동 일정 추가해 줘")
        expected = self.draft("모레 15:00~16:00 회의 일정 추가해 줘")["write"]
        for choice in (
            "오전 말고 저녁에", "내일 오전 말고 오후", "내일말고 모레", "내일 말고 다음 주 월요일", "15:00 말고 16:00",
            "내일 말고 다음 주 15:00~16:00", "내일 말고 이번 주말", "내일 말고 다음 달 3일",
        ):
            with self.subTest(choice=choice):
                pending = self.draft(choice + " 회의 일정 추가해 줘", first)
                self.assertTrue(pending.get("pending_event"))
                final = self.draft("모레 15:00~16:00", pending)
                self.assertEqual(final["writes"], [first["write"], expected])

    def test_rejected_date_is_never_used_as_the_selected_day(self):
        rest = " 13:00~14:00 독서 일정 추가해 줘"
        for marker in (" 대신 ", "이 아니라 ", "이 아닌 ", " 대신에 ", "이 아니고 ", " 말고 "):
            with self.subTest(marker=marker):
                first = self.draft("1월 5일" + marker + "7일에" + rest)
                self.assertIsNone(first["write"])
                self.assertEqual(self.draft("7일", first)["write"], self.draft("1월 7일" + rest)["write"])

    def test_time_only_cannot_resolve_a_weekday_disagreement(self):
        for date in ("내일(일)", "내일 ( 일 )", "1월 2일 ( 일요일 )", "1월 2일 일요일", "1월 2일(일요일)"):
            pending = self.draft(f"{date} 15:00~16:00 운동 일정 추가해 줘")
            self.assertIsNone(pending["write"])
            revised = self.draft("17:00~18:00", pending)
            self.assertIsNone(revised["write"])
            direct = self.draft("모레 17:00~18:00 운동 일정 추가해 줘")
            self.assertEqual(self.draft("모레", revised)["write"], direct["write"])

    def test_weekdays_belong_to_the_date_not_the_title(self):
        direct = self.draft("모레 15:00~16:00 운동 일정 추가해 줘")["write"]
        for date in ("내일(토)에", "내일 ( 토 )에", "내일(토요일)", "1월 2일 토요일"):
            proposal = self.draft(f"{date} 15:00~16:00 운동 일정 추가해 줘")
            self.assertEqual(proposal["write"]["action"]["title"], "운동")
            self.assertEqual(self.draft("모레", proposal)["write"], direct)
        for date in ("1월 2일 토요일 또는 3일 일요일", "1월 2일·3일", "내일(일)"):
            pending = self.draft(f"{date} 15:00~16:00 운동 일정 추가해 줘")
            self.assertIsNone(pending["write"])
            self.assertEqual(self.draft("모레", pending)["write"], direct)

    def test_dated_choices_consume_attached_particles(self):
        expected = self.draft("1월 7일에 17:00~18:00 운동 일정 추가해 줘")["write"]
        self.assertIsNotNone(expected)
        for choices in (
            "1월 5일에 09:00~10:00 또는 1월 6일에 13:00~14:00",
            "내일이나 모레에 09:00~10:00",
        ):
            prompt = self.draft(f"{choices} 운동 일정 추가해 줘")
            self.assertIsNone(prompt["write"])
            self.assertEqual(
                self.draft("1월 7일에 17:00~18:00", prompt)["write"], expected
            )

    def test_clarify_different_days_without_assuming_a_date(self):
        request = self.draft(
            "내일 15:00~16:00 또는 모레 17:00~18:00 기획 회의 일정 추가해 줘"
        )
        self.assertIsNone(request["write"])
        self.assertIsNone(self.draft("17:00~18:00", request)["write"])
        expected = self.draft("모레 17:00~18:00 기획 회의 일정 추가해 줘")
        self.assertIsNotNone(expected["write"])
        self.assertEqual(
            self.draft("모레 17:00~18:00", request)["write"], expected["write"]
        )

    def test_choose_one_initial_calendar_range(self):
        for separator, suffix in (
            ("또는", ""),
            ("아니면", ""),
            ("혹은", ""),
            (", 또는", ""),
            ("또는", " (KST)"),
        ):
            request = self.draft(
                f"내일 15:00~16:00 {separator} 17:00~18:00{suffix} 기획 회의 일정 추가해 줘"
            )
            self.assertIsNone(request["write"])
            expected = self.draft("내일 17:00~18:00 기획 회의 일정 추가해 줘")
            self.assertEqual(
                self.draft("내일 17:00~18:00", request)["write"], expected["write"]
            )
            self.assertIsNotNone(expected["write"])

    def test_date_particles_on_initial_and_corrected_days(self):
        expected = self.draft("2027-01-05 09:00~10:00 운동 일정 추가해 줘")["write"]
        self.assertIsNotNone(expected)
        for day in ("1월 5일", "2027년 1월 5일", "2027-01-05"):
            for particle in ("에", "에는", "은", "로", "부터"):
                message = f"{day}{particle} 09:00~10:00"
                self.assertEqual(
                    self.draft(f"{message} 운동 일정 추가해 줘")["write"], expected
                )
                self.assertEqual(
                    self.draft(message, self.draft("운동 일정 추가해 줘"))["write"],
                    expected,
                )
            self.assertEqual(
                self.draft(
                    f"{day}로 바꿔 줘",
                    self.draft("내일 09:00~10:00 운동 일정 추가해 줘"),
                )["write"],
                expected,
            )
        for days in ("내일이나 모레", "오늘이나 내일", "1월 5일이나 1월 6일"):
            self.assertIsNone(
                self.draft(f"{days} 09:00~10:00 운동 일정 추가해 줘")["write"]
            )

    def test_calendar_tokens_inside_titles_preserve_day_and_steps(self):
        baseline = self.draft("내일 09:00~10:00 일정 추가해 줘")
        reference = self.draft("내일 09:00~10:00 운동 일정 추가해 줘")["write"]
        for title in (
            "오늘의집 입점",
            "내일의 계획",
            "3시즌 기획",
            "요약 추가 회의",
            "추천 제외 회의",
        ):
            with self.subTest(title=title):
                reply = self.draft(f"{title} 09:00~10:00", baseline)
                self.assertEqual(reply["steps"], ["reason"])
                self.assertEqual(
                    reply["write"]["action"], dict(reference["action"], title=title)
                )

    def test_appended_event_title_also_preserves_steps(self):
        initial = self.draft("내일 09:00~10:00 운동 일정 추가해 줘")
        pending = self.draft("모레 15:00~16:00 일정 추가해 줘", initial)
        answer = self.draft("요약 추가 회의 15:00~16:00", pending)
        self.assertEqual(answer["steps"], ["reason"])
        self.assertEqual(answer["writes"][1]["action"]["title"], "요약 추가 회의")

    def test_title_reply_does_not_request_extra_steps(self):
        for budget in (2, 24):
            self.app.config["limits"] = {"budget": budget}
            direct = self.draft("내일 09:00~10:00 계획 검토 회의 일정 추가해 줘")
            pending = self.draft("내일 09:00~10:00 일정 추가해 줘")
            answer = self.draft("계획 검토 회의 09:00~10:00", pending)
            self.assertEqual(answer["steps"], direct["steps"])
            self.assertEqual(answer["write"], direct["write"])
            self.assertIsNotNone(answer["write"])

    def test_missing_title_accepts_title_and_clock_reply(self):
        draft = self.draft("내일 15:00~16:00 일정 추가해 줘")
        self.assertIsNone(draft["write"])
        expected = self.draft("내일 15:00~16:00 기획 회의 일정 추가해 줘")
        self.assertIsNotNone(expected["write"])
        for reply in ("기획 회의 15:00~16:00", "내일 15:00~16:00 기획 회의"):
            self.assertEqual(self.draft(reply, draft)["write"], expected["write"])

    def test_compound_time_management_title(self):
        for title in ("프로젝트 시간 관리", "주간 업무 시간 관리"):
            plan = self.draft(f"내일 15:00~16:00 {title} 일정 추가해 줘")
            self.assertEqual(plan["write"]["action"]["title"], title)

    def test_clock_suffix_is_not_a_zone_name(self):
        plan = self.draft("내일 오후 3시부터 4시까지 시간 관리 일정 잡아 줘")
        self.assertEqual(plan["write"]["action"]["title"], "시간 관리")
        monthly = self.draft("내일 15:00~16:00 월간 시간 관리 일정 추가해 줘")
        self.assertEqual(monthly["write"]["action"]["title"], "월간 시간 관리")

    def test_ordinary_title_words_are_not_explicit_zones(self):
        plan = self.draft("내일 09:00~10:00 feed the cat 일정 추가해 줘")
        self.assertEqual(plan["write"]["action"]["title"], "feed the cat")
        lunch = self.draft("내일 12:00~13:00 점심 시간 일정 추가해 줘")
        self.assertEqual(lunch["write"]["action"]["title"], "점심 시간")

    def test_clearing_corrected_event_does_not_replay_rejected_clock(self):
        draft = self.draft("내일 09:00~10:00 UTC 운동 일정 추가해 줘")
        corrected = self.draft("11:00~12:00", draft)
        self.assertTrue(corrected["write"])
        corrected["write"] = None
        self.assertIsNone(self.draft("13:00~14:00", corrected)["write"])

    def test_bare_calendar_word_in_title_is_not_a_destination(self):
        targets = self.app.config["targets"]
        targets["work"] = dict(targets["home"], calendar_id="work")
        plan = self.draft("내일 09:00~10:00 work 프로젝트 착수 회의 일정 추가해 줘")
        self.assertIsNone(plan["write"])
        selected = self.draft("home", plan)["write"]
        self.assertEqual(selected["name"], "home")
        self.assertEqual(selected["action"]["title"], "work 프로젝트 착수 회의")

    def test_destination_removes_only_the_matched_calendar_token(self):
        for title in ("homework 회의", "home 회의"):
            draft = self.draft(
                f"내일 09:00~10:00 {title} 일정을 home 캘린더에 추가해 줘"
            )
            self.assertEqual(draft["write"]["name"], "home")
            self.assertEqual(draft["write"]["action"]["title"], title)

    def test_explicit_target_wins_over_calendar_name_in_title(self):
        request = "내일 09:00~10:00 home 회의 일정을 {} 캘린더에 추가해 줘"
        for target in ("team", "tasks", "missing"):
            self.assertIsNone(self.draft(request.format(target))["write"])
        self.app.config["targets"]["work"] = self.app.config["targets"]["home"].copy()
        write = self.draft(request.format("work"))["write"]
        self.assertEqual(write["name"], "work")
        self.assertEqual(write["action"]["title"], "home 회의")

    def test_calendar_choice_completes_an_earlier_clarification(self):
        self.app.config["targets"]["work"] = self.app.config["targets"]["home"].copy()
        for title, target in (("home 회의", "missing "), ("운동", "")):
            request = f"내일 09:00~10:00 {title} 일정을 {target}캘린더에 추가해 줘"
            prior = self.draft(request)
            self.assertIsNone(prior["write"])
            expected = self.draft(
                f"내일 09:00~10:00 {title} 일정을 work 캘린더에 추가해 줘"
            )
            for followup in ("work", "work 캘린더로 바꿔 줘"):
                self.assertEqual(
                    self.draft(followup, prior)["write"], expected["write"]
                )

    def test_titles_are_not_time_zone_instructions(self):
        for phrase in (
            '"독서 시간"',
            "“home UTC 일정”",
            "아이와 보내는 시간",
            "자유 시간",
        ):
            first = self.draft(f"내일 09:00~10:00 {phrase} 일정 추가해 줘")
            title = phrase.strip('"“”')
            self.assertEqual(first["write"]["action"]["title"], title)
            moved = self.draft("11:00~12:00", first)
            self.assertEqual(moved["write"]["action"]["title"], title)

    def test_time_correction_survives_a_later_calendar_choice(self):
        self.app.config["targets"]["work"] = self.app.config["targets"]["home"].copy()
        first = self.draft("내일 09:00~10:00 UTC 운동 일정 추가해 줘")
        corrected = self.draft("11:00~12:00", first)
        self.assertIsNone(corrected["write"])
        expected = self.draft("내일 11:00~12:00 운동 일정을 work 캘린더에 추가해 줘")
        self.assertEqual(self.draft("work", corrected)["write"], expected["write"])

    def test_full_calendar_alias_cannot_fall_back_to_its_suffix(self):
        targets = self.app.config["targets"]
        targets["work"] = dict(targets["home"], calendar_id="work")
        request = "내일 09:00~10:00 운동 일정을 my work 캘린더에 추가해 줘"
        prior = self.draft(request)
        self.assertIsNone(prior["write"])
        self.assertEqual(self.draft("work", prior)["write"]["action"]["title"], "운동")
        targets["my work"] = dict(targets["home"], calendar_id="mine")
        write = self.draft(request)["write"]
        self.assertEqual(write["name"], "my work")
        self.assertEqual(write["action"]["title"], "운동")

    def test_title_particles_and_separators_inside_calendar_names(self):
        targets = self.app.config["targets"]
        for alias in ("work", "관리", "project - work", "회사 일정 관리"):
            targets[alias] = dict(targets["home"], calendar_id=alias)
        for phrase, target in (
            ("기획 회의를", "work"),
            ("“기획 회의”를", "work"),
            ("기획 회의 일정을", "project - work"),
            ("기획 회의 일정을", "회사 일정 관리"),
            ("기획 회의 일정을", '"work"'),
        ):
            draft = self.draft(f"내일 09:00~10:00 {phrase} {target} 캘린더에 추가해 줘")
            self.assertEqual(draft["write"]["name"], target.strip('"'))
            self.assertEqual(draft["write"]["action"]["title"], "기획 회의")
        for alias in ("my - work", "개인 일정 work"):
            prior = self.draft(
                f"내일 09:00~10:00 운동 일정을 {alias} 캘린더에 추가해 줘"
            )
            self.assertIsNone(prior["write"])
            self.assertEqual(
                self.draft("work", prior)["write"]["action"]["title"], "운동"
            )

    def test_explicit_alias_is_opaque_to_clock_and_date_parsing(self):
        targets = self.app.config["targets"]
        for alias in ("공부 시간", "UTC", "내일 09:00"):
            targets[alias] = dict(targets["home"], calendar_id=alias)
            first = self.draft(
                f"내일 09:00~10:00 영어 공부 일정을 {alias} 캘린더에 추가해 줘"
            )
            self.assertEqual(first["write"]["name"], alias)
            self.assertEqual(first["write"]["action"]["title"], "영어 공부")
            prior = self.draft("내일 09:00~10:00 영어 공부 일정 추가해 줘")
            self.assertEqual(self.draft(alias, prior)["write"], first["write"])

    def test_title_and_alias_literals_do_not_change_the_instruction(self):
        targets = self.app.config["targets"]
        for name in (
            "work",
            "매일",
            "운동 09:00, 주말",
            "일정 삭제",
            "새 캘린더에 연습",
        ):
            targets[name] = dict(targets["home"], calendar_id=name)
            for title in (
                "가을 운동",
                "업무를 위한 회의",
                "“매일 운동”",
                "“회의, 준비”",
            ):
                request = f"내일 09:00~10:00 {title} 일정을 {name} 캘린더에 추가해 줘"
                first = self.draft(request)
                self.assertEqual(first["write"]["action"]["title"], title.strip("“”"))
                self.assertEqual(first["write"]["name"], name)
        self.assertIsNone(
            self.draft("내일 09:00~10:00 매일 운동 일정 추가해 줘")["write"]
        )

    def test_unknown_destination_cannot_supply_a_date_and_known_suffix(self):
        for date in ("", "내일 "):
            draft = self.draft(
                f"{date}09:00~10:00 회의 일정을 내일 home 캘린더에 추가해 줘"
            )
            self.assertIsNone(draft["write"])

    def test_destination_suffix_and_literal_workflow_words(self):
        targets = self.app.config["targets"]
        for name in ("관리", "요약 추가"):
            targets[name] = dict(targets["home"], calendar_id=name)
        self.assertIsNone(
            self.draft(
                "내일 09:00~10:00 기획 회의를 회사 일정 관리 캘린더에 추가해 줘"
            )["write"]
        )
        prior = self.draft("다음 할 일 추천해 줘")
        for title in ("저녁 노을", "“추천 제외 회의”"):
            draft = self.draft(
                f"내일 09:00~10:00 {title} 일정을 요약 추가 캘린더에 추가해 줘", prior
            )
            self.assertEqual(draft["write"]["action"]["title"], title.strip("“”"))
            self.assertEqual(draft["steps"], ["reason", "recommend"])
            self.assertEqual(self.draft("추천 제외", draft)["steps"], ["reason"])

    def test_bare_event_noun_after_a_literal_hangul_ending(self):
        for title in ("저녁 노을", "마을 회의", "가을 운동"):
            draft = self.draft(f"내일 09:00~10:00 {title} 일정 home 캘린더에 추가해 줘")
            self.assertEqual(draft["write"]["action"]["title"], title)
            self.assertEqual(draft["write"]["name"], "home")

    def test_event_titles_and_retired_targets_do_not_override_workflow(self):
        first = self.draft("내일 09:00~10:00 추천 보고 일정 추가해 줘")
        self.assertEqual(first["steps"], ["reason"])
        self.app.config["targets"]["work"] = dict(
            self.app.config["targets"]["home"], calendar_id="work"
        )
        second = self.draft("내일 11:00~12:00 회의 일정을 work 캘린더에 추가해 줘")
        prior = dict(first, write=None, writes=[first["write"], second["write"]])
        del self.app.config["targets"]["home"]
        revised = self.draft("추천 단계 추가", prior)
        self.assertEqual(revised["steps"], ["reason", "recommend"])
        for draft in (first, prior):
            removed = self.draft("일정 모두 삭제해 줘", draft)
            self.assertTrue(removed["calendar_cleared"])
            self.assertFalse(removed.get("writes") or removed["write"])
        self.assertEqual(revised["write"], second["write"])

    def test_event_command_is_not_a_step_edit(self):
        first = self.draft("내일 09:00~10:00 운동 일정 추가해 줘")
        for text, title in [
            ("계획 검토 회의 잡아 줘", "계획 검토 회의"),
            ("추천 단계 추가 일정 추가해 줘", "추천 단계 추가"),
        ]:
            request = f"내일 11:00~12:00 {text}"
            for previous in (None, first):
                plan = self.draft(request, previous)
                self.assertEqual(plan["steps"], ["reason"])
                event = plan["writes"][1] if previous else plan["write"]
                self.assertEqual(event["action"]["title"], title)

    def test_incomplete_new_meeting_asks_for_time_without_reusing_prior_event(self):
        prior = self.draft("내일 09:00~10:00 운동 일정 추가해 줘")
        changed = self.draft("계획 검토 회의 잡아 줘", prior)
        self.assertEqual(changed["write"], prior["write"])
        self.assertEqual(changed["steps"], ["reason"])
        self.assertIn("시간", changed["reply"])

        resolved = self.draft("모레 오후 3시부터 4시까지", changed)
        self.assertEqual(resolved["writes"][0], prior["write"])
        self.assertEqual(resolved["writes"][1]["action"]["title"], "계획 검토 회의")
        cleared = self.draft("일정 빼 줘", prior)
        fresh = self.draft("모레 기획 회의 일정 추가해 줘", cleared)
        self.assertEqual(
            self.draft("15:00~16:00", fresh)["write"]["action"]["title"], "기획 회의"
        )

    def test_pending_event_survives_workflow_edits_and_cancels_independently(self):
        prior = self.draft("내일 09:00~10:00 운동 일정 추가해 줘")
        pending = self.draft("계획 검토 회의 잡아 줘", prior)
        cancelled = self.draft("회의 취소해 줘", pending)
        self.assertEqual(cancelled["write"], prior["write"])
        self.assertNotIn("pending_event", cancelled)
        edited = self.draft("추천 단계 추가", pending)
        result = self.draft("모레 오후 3시부터 4시까지", edited)
        self.assertEqual(result["writes"][0], prior["write"])
        self.assertEqual(result["writes"][1]["action"]["title"], "계획 검토 회의")
        self.assertEqual(result["steps"], ["reason", "recommend"])
        self.assertTrue(self.draft("일정 모두 삭제해 줘", pending)["calendar_cleared"])

    def test_pending_date_is_stable_across_midnight_until_explicitly_changed(self):
        prior = self.draft("내일 09:00~10:00 운동 일정 추가해 줘")
        for base in (None, prior):
            pending = self.draft("내일 기획 회의 일정 추가해 줘", base)
            with patch(
                "studio.time.time",
                return_value=datetime.fromisoformat(
                    "2027-01-02T00:01:00+09:00"
                ).timestamp(),
            ):
                for answer, day in (("15:00~16:00", 2), ("내일 15:00~16:00", 3)):
                    changed = self.draft(answer, pending)
                    event = changed["writes"][1] if base else changed["write"]
                    expected = datetime.fromisoformat(f"2027-01-0{day}T15:00:00+09:00")
                    self.assertEqual(event["action"]["start"], expected.timestamp())

    def test_pending_date_survives_a_step_add_across_midnight(self):
        for prior in (None, self.draft("내일 09:00~10:00 운동 일정 추가해 줘")):
            pending = self.draft("내일 기획 회의 일정 추가해 줘", prior)
            edited = self.draft("추천 단계 추가", pending)
            self.assertEqual(edited["pending_date"], "2027-01-02")
            with patch(
                "studio.time.time",
                return_value=datetime.fromisoformat(
                    "2027-01-02T00:01:00+09:00"
                ).timestamp(),
            ):
                result = self.draft("15:00~16:00", edited)
            event = result["writes"][-1] if prior else result["write"]
            self.assertEqual(
                event["action"]["start"],
                datetime.fromisoformat("2027-01-02T15:00:00+09:00").timestamp(),
            )

    def test_calendar_alias_cannot_change_pending_date(self):
        self.app.config["targets"]["내일"] = self.app.config["targets"]["home"]
        draft = self.draft("모레 기획 회의 일정 추가해 줘")
        selected = self.draft("내일", draft)
        self.assertEqual(selected["pending_date"], "2027-01-03")
        event = self.draft("15:00~16:00", selected)["write"]
        self.assertEqual(event["name"], "내일")
        self.assertEqual(
            event["action"]["start"],
            datetime.fromisoformat("2027-01-03T15:00:00+09:00").timestamp(),
        )

    def test_declined_change_does_not_poison_the_pending_event(self):
        original = self.draft("내일 09:00~10:00 운동 일정 추가해 줘")
        pending = self.draft("내일 기획 회의 일정 추가해 줘", original)
        asked = self.draft("다른 일정 취소해 줘", pending)
        self.assertEqual(asked["pending_event"], pending["pending_event"])
        edited = self.draft("추천 단계 추가", asked)
        self.assertEqual(
            self.draft("15:00~16:00", edited)["writes"],
            self.draft("15:00~16:00", pending)["writes"],
        )

    def test_retired_single_calendar_is_never_replaced_by_a_new_default(self):
        first = self.draft("내일 09:00~10:00 운동 일정 추가해 줘")
        targets = self.app.config["targets"]
        targets["new"] = targets.pop("home")
        for change in (
            '내일 09:00~10:00 "캘린더에 쓰기 연습" 일정 추가해 줘',
            '내일 09:00~10:00 "new 캘린더에" 일정 추가해 줘',
            "제목을 운동 회의로 바꿔 줘",
            "모레로 바꿔 줘",
            "추천 단계 추가해 줘",
        ):
            current = self.draft(change, first)
            self.assertIsNone(current["write"])
            self.assertIn("캘린더", current["reply"])

        for selection in (
            "new",
            "new 캘린더에",
            "내일 09:00~10:00 운동 일정을 new 캘린더에 추가해 줘",
        ):
            current = self.draft(selection, first)
            self.assertTrue(current["retargeted"])
            self.assertEqual(current["write"], dict(first["write"], name="new"))

    def test_rename_never_edits_steps(self):
        prior = self.draft("내일 09:00~10:00 운동 일정 추가해 줘")
        for name in ("계획 검토 회의", "추천 단계 추가", "매일 운동"):
            changed = self.draft(f"일정 제목을 {name}로 바꿔 줘", prior)
            self.assertEqual(changed["steps"], ["reason"])
            self.assertEqual(changed["write"]["action"]["title"], name)

    def test_compound_duration(self):
        for duration in ("1시간 30분", "한 시간 30분"):
            plan = self.draft(f"내일 09:00부터 {duration} 동안 운동 일정 추가해 줘")
            event = plan["write"]["action"]
            self.assertEqual(event["end"] - event["start"], 5400)
            self.assertEqual(event["title"], "운동")
        self.assertIsNone(
            self.draft("내일 09:00부터 1시간 75분 동안 운동 일정 추가해 줘")["write"]
        )

    def test_clock_suffix_never_becomes_an_event_title(self):
        for suffix in (
            ":30",
            "Z",
            " Europe/Paris",
            " JST",
            " CET",
            " UTC",
            " GMT",
            "-05",
            "+0900",
            "+09:00",
            ".5",
        ):
            plan = self.draft(f"내일 09:00{suffix}부터 30분 동안 운동 일정 추가해 줘")
            self.assertIsNone(plan["write"])
            self.assertIn("시간대", plan["reply"])

    def test_draft_respects_current_grants(self):
        for disabled in ("ask", "graph", "index", "resolve", "reason"):
            self.app.config["permissions"] = {disabled: False}
            with self.assertRaises(PermissionError):
                self.draft("지난 회의를 정리해 줘")
        self.app.config["permissions"] = {"recommend": False}
        draft = self.draft("지난 회의를 정리하고 자료를 추천해 줘")
        self.assertEqual(draft["steps"], ["reason", "consolidate"])
        self.assertNotIn("recommend", draft["available_steps"])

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
        expected = self.draft("내일 오후 3시부터 4시까지 기획 회의 일정 잡아 줘")
        for choices in ("오후 3시나 4시에", "오후 3시 또는 4시부터 한 시간 동안"):
            prior = self.draft(f"내일 {choices} 기획 회의 일정 잡아 줘")
            self.assertIsNone(prior["write"])
            corrected = self.draft("오후 3시부터 4시까지", prior)
            self.assertEqual(corrected["write"], expected["write"])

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

    def test_uncertain_or_unsupported_edits_keep_reviewed_events(self):
        for request in (
            "내일 09:00~10:00 운동 일정 추가해 줘",
            "내일 09:00~10:00 운동과 13:00~14:00 점심 일정 추가해 줘",
        ):
            plan = self.draft(request)
            before = plan.get("writes") or [plan["write"]]
            before[0]["action"]["title"] = "변경한 운동"
            for message in (
                "매주 월요일 산책 일정 추가해 줘",
                "모레 17:00~18:00 산책 추가해 줘",
                "모레 17:00~18:00 취소 회의 일정 추가해 줘",
            ):
                result = self.draft(message, plan)
                self.assertEqual(result.get("writes") or [result["write"]], before)
            for msg in (
                "추천 단계를 추가하고 모레 17:00~18:00 산책 일정 추가해 줘",
                "추천 단계 삭제하고 일정 취소해 줘",
            ):
                revised = self.draft(msg, plan)
                self.assertEqual(revised.get("writes") or [revised["write"]], before)
                self.assertNotIn("뺐어요", revised["reply"])
            if len(before) > 1:
                for msg in ("회의 삭제해 줘", "회의 모두 취소해 줘", "일정 삭제해 줘"):
                    self.assertEqual(self.draft(msg, plan)["writes"], before)
            removed = self.draft("일정 모두 삭제해 줘", plan)
            self.assertFalse(removed.get("writes") or removed["write"])

    def test_append_preserves_single_manual_event(self):
        plan = self.draft("내일 09:00~10:00 운동 일정 추가해 줘")
        first = plan["write"]
        first["action"]["title"] = "변경한 운동"
        revised = self.draft("모레 17:00~18:00 산책 일정 추가해 줘", plan)
        self.assertEqual(revised["writes"][0], first)
        self.assertEqual(revised["writes"][1]["action"]["title"], "산책")
        self.assertEqual(
            self.draft("모레 17:00 산책 일정 추가해 줘", plan)["write"], first
        )

    def test_same_day_list_and_append_after_manual_edit(self):
        plan = self.draft("내일 09:00~10:00 운동과 13:00~14:00 점심 일정 추가해 줘")
        first, second = plan["writes"]
        self.assertEqual(first["action"]["title"], "운동")
        self.assertEqual(second["action"]["start"] - first["action"]["start"], 14400)
        second["action"]["title"] = "팀 점심"
        revised = self.draft("모레 17:00~18:00 산책 일정 추가해 줘", plan)
        self.assertEqual(revised["writes"][:2], [first, second])
        self.assertEqual(revised["writes"][2]["action"]["title"], "산책")

    def test_lower_limit_keeps_unsaved_rows_until_explicit_removal(self):
        one = self.draft("내일 09:00~10:00 운동 일정 추가해 줘")
        two = self.draft("내일 11:00~12:00 회의 일정 추가해 줘", one)
        for draft, policy in [
            (one, {"events": 0}),
            (two, {"events": 1}),
            (two, {"budget": 2}),
        ]:
            self.app.config["limits"] = policy
            reply = self.draft("추천 단계 추가", draft)
            self.assertTrue(reply["keep_editor"])
            self.assertFalse(reply.get("writes") or reply.get("write"))
            removed = self.draft("일정 모두 삭제", draft)
            self.assertTrue(removed["calendar_cleared"])
        self.assertEqual(self.draft("추천 단계 추가", one)["write"], one["write"])

    def test_pending_clarification_survives_temporary_limit(self):
        first = self.draft("내일 09:00~10:00 운동 일정 추가해 줘")
        pending = self.draft("모레 회의 일정 추가해 줘", first)
        expected = self.draft("15:30~16:30", pending)
        self.app.config["limits"] = {"events": 1}
        limited = self.draft("15:30~16:30", pending)
        self.assertTrue(limited["keep_editor"])
        self.assertEqual(limited["pending_date"], pending["pending_date"])
        self.app.config["limits"] = {"events": 2}
        retried = self.draft("15:30~16:30", limited)
        self.assertEqual(retried["writes"], expected["writes"])
        self.assertEqual(retried["writes"][0], first["write"])

    def test_repair_missing_interval_separator(self):
        bad = self.draft("내일 09:00 10:00 회의 일정 추가해 줘")
        self.assertIsNone(bad["write"])
        fixed = self.draft("09:00~10:00", bad)
        self.assertEqual(
            fixed["write"], self.draft("내일 09:00~10:00 회의 일정 추가해 줘")["write"]
        )
        pending = self.draft("내일 운동 일정 추가해 줘", fixed)
        malformed = self.draft("13:00 14:00", pending)
        revised = self.draft("13:00~14:00", malformed)
        self.assertEqual(
            revised["writes"], self.draft("13:00~14:00", pending)["writes"]
        )

    def test_time_clarification_with_creation_suffix(self):
        first = self.draft("내일 09:00~10:00 운동 일정 추가해 줘")
        for previous in (None, first):
            pending = self.draft("모레 기획 회의 일정 추가해 줘", previous)
            expected = self.draft("15:00~16:00", pending)
            self.assertTrue(expected.get("writes") or expected.get("write"))
            for source in (pending, self.draft("다른 일정 취소해 줘", pending)):
                for clarification in (
                    "15:00~16:00 일정 추가해 줘",
                    "15:00~16:00에 일정 추가해 줘",
                    "모레 15:00~16:00 일정 추가해 줘",
                    "오후 3시부터 1시간 동안 일정 추가해 줘",
                    "오후 3시부터 4시까지로 일정 잡아 줘",
                ):
                    result = self.draft(clarification, source)
                    for key in ("write", "writes"):
                        self.assertEqual(result.get(key), expected.get(key))

    def test_title_only_event_accepts_date_and_time_reply(self):
        pending = self.draft("기획 회의 일정 추가해 줘")
        result = self.draft("모레 15:00~16:00 일정 추가해 줘", pending)
        expected = self.draft("모레 15:00~16:00 기획 회의 일정 추가해 줘")
        self.assertEqual(result["write"], expected["write"])

    def test_preserve_event_noun_in_meeting_title(self):
        for suffix in ("일정 추가해 줘", "추가해 줘"):
            draft = self.draft("내일 09:00~10:00 고객 일정 조율 회의 " + suffix)
            self.assertEqual(draft["write"]["action"]["title"], "고객 일정 조율 회의")

    def test_clarifying_interval_can_include_calendar_and_particles(self):
        self.app.config["targets"]["work"] = self.app.config["targets"]["home"].copy()
        pending = self.draft("기획 회의 일정 추가해 줘")
        expected = self.draft("work에 내일 15:00~16:00", pending)["write"]
        self.assertEqual(expected["action"]["title"], "기획 회의")
        for reply in (
            "work 캘린더에 내일 15:00~16:00 일정 추가해 줘",
            "work에 내일 15:00~16:00 일정으로 잡아 줘",
            "내일 오후 3시부터 4시까지 work 캘린더에 추가해 줘",
        ):
            self.assertEqual(self.draft(reply, pending)["write"], expected)

    def test_unrecognized_reply_does_not_block_later_time(self):
        self.app.config["targets"]["work"] = self.app.config["targets"]["home"].copy()
        pending = self.draft("기획 회의 일정 추가해 줘")
        choice = self.draft("work", pending)
        expected = self.draft("모레 15:00~16:00", choice)["write"]
        self.assertEqual(
            self.draft("시간은 모레 오후 3시부터 4시까지", choice)["write"], expected
        )
        rejected = self.draft("아직 모르겠어", choice)
        self.assertTrue(rejected["keep_editor"])
        self.assertEqual(self.draft("모레 15:00~16:00", rejected)["write"], expected)

    def test_time_prompt_example_is_a_valid_reply(self):
        first = self.draft("내일 09:00~10:00 운동 일정 추가해 줘")
        for prior in (None, first):
            pending = self.draft("기획 회의 일정 추가해 줘", prior)
            example = pending["reply"].split("예를 들어 ")[1]
            expected = self.draft("내일 오후 3시부터 4시까지", pending)
            for answer in (example, example.rstrip(".")):
                result = self.draft(answer, pending)
                for field in ("write", "writes"):
                    self.assertEqual(result.get(field), expected.get(field))

    def test_date_correction_precedes_replacement_time(self):
        self.app.config["targets"]["work"] = self.app.config["targets"]["home"].copy()
        pending = self.draft("기획 회의 일정 추가해 줘")
        choice = self.draft("work", pending)
        expected = self.draft("모레 17:00~18:00", choice)["write"]
        for bad in ("내일 15:00~16:00 PST", "내일 15:00~16:00 말고"):
            declined = self.draft(bad, choice)
            corrected = self.draft("모레", declined)
            self.assertIsNone(corrected["write"])
            self.assertEqual(self.draft("17:00~18:00", corrected)["write"], expected)

    def test_rejected_clock_separator_does_not_become_a_title(self):
        pending = self.draft("기획 회의 일정 추가해 줘")
        rejected = self.draft("내일 15:00 그리고 16:00", pending)
        self.assertIsNone(rejected["write"])
        expected = self.draft("내일 17:00~18:00", pending)
        self.assertEqual(
            self.draft("내일 17:00~18:00", rejected)["write"], expected["write"]
        )

    def test_calendar_alternatives_never_replace_pending_details(self):
        first = self.draft("내일 09:00~10:00 운동 일정 추가해 줘")
        for prior in (None, first):
            pending = self.draft("모레 회의 일정 추가해 줘", prior)
            expected = self.draft("15:00~16:00", pending)
            for alternatives in (
                "내일 또는 모레",
                "17:00~18:00 또는 19:00~20:00",
                "11:00부터 1시간 동안 또는 2시간 동안",
                "home 캘린더에 work 캘린더에",
            ):
                rejected = self.draft(alternatives, pending)
                self.assertTrue(rejected["keep_editor"])
                corrected = self.draft("15:00~16:00", rejected)
                for field in ("write", "writes"):
                    self.assertEqual(corrected.get(field), expected.get(field))

    def test_shared_budget_rejects_lossy_calendar_and_step_edits(self):
        self.app.config["limits"] = {"budget": 2}
        first = self.draft("지난주 회의 내용을 정리해 줘")
        event = "내일 09:00~10:00 운동 일정 추가해 줘"
        limited = self.draft(event, first)
        self.assertTrue(limited["keep_editor"])
        self.assertEqual(limited["steps"], first["steps"])
        pending = self.draft("모레 수영 일정 추가해 줘", self.draft(event))
        result = self.draft("추천 단계 추가해 줘", pending)
        self.assertTrue(result["keep_editor"])
        self.assertIn("한도", result["reply"])
        self.assertEqual(result["pending_event"], pending["pending_event"])

    def test_batch_limit_and_team_scope(self):
        lines = [f"내일 09:00~10:00 회의 {i} 일정 추가" for i in range(22)]
        valid = "\n".join(lines[:21])
        self.assertEqual(len(self.draft(valid)["writes"]), 21)
        self.assertFalse(self.draft(valid, team="lab").get("writes"))
        overflow = self.draft("\n".join(lines))
        self.assertFalse(overflow.get("writes"))
        self.assertIn("21", overflow["reply"])
