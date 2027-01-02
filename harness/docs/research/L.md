# L. Services where completing a task is the wrong success metric

Checked 2027-01-01. The product evidence below describes published behavior. No live sessions or user reports were used. The proposed Rust interfaces and tests are inferences.

## Accessible visual assistance

[Be My Eyes support, 2026-07-01](https://support.bemyeyes.com/hc/en-us/articles/18133134809105-Using-Be-My-AI) documents photo questions and an option to call a volunteer. A blind user unsure about a label can seek a second opinion. High confidence in the documented option. The page does not establish what context a volunteer receives or how quickly someone answers.

Give each image a revision and each human handoff a consent scope and connection state. Keep the original question available locally. Test replacing a photo while its answer is pending. A late answer must stay attached to the old photo. A volunteer timeout must leave the caller able to retry without sending either image automatically.

## Spoken practice

[Duolingo's launch description, 2024-09-24](https://blog.duolingo.com/video-call/) describes adapting to proficiency and repeating or slowing down on request. Its [2026-02-09 teaching guide](https://blog.duolingo.com/covering-all-the-bases-duolingos-approach-to-speaking-skills/) still lists video calls. High confidence in the advertised mode. Learning gains and course coverage remain unverified.

A learner needs another attempt. Track the exercise, speaker, attempt and requested pace separately. Let the tutor repeat a prompt without advancing the exercise. Test a request to slow down followed by silence. Neither event should count as a completed answer or consume an attempt.

## Live interpretation

[Samsung Korea, 2024-08-14](https://news.samsung.com/kr/갤럭시-ai-펼쳐보기-갤럭시-z-폴드6-z-플립6와-함께-여행-떠) demonstrates listening mode for a museum tour on Galaxy Z foldables. Visitors can follow a guide without interrupting. This is a vendor scenario with high confidence for the named launch devices only. Current language coverage and end-to-end delay remain unknown.

Track the audio stream, segment, revision, destination and playback deadline. Allow revised captions to replace partial text. Test switching tours while translation is pending. No audio or caption from the previous tour should reach the new audience.

## Group deliberation

[Science, 2024-10-18](https://www.science.org/doi/10.1126/science.adq2852) reports that the Habermas Machine incorporated minority critiques into revised group statements while majority support increased. This is experimental evidence for facilitated drafting. It establishes neither production availability nor unanimous agreement.

A community panel can revise a proposal while preserving dissent. Store private submissions separately from shared drafts. Bind critiques and votes to draft versions. Test a late vote for a superseded draft and an abstention. Neither should count toward approval of the new text. Keep unresolved objections visible without exposing private submissions.

## Implementation priority

Start with typed session events carrying the participant, audience, source revision and turn ID. Check them at delivery, since cancellation can race with a completed response. Keep scoring, disclosure rules and voting thresholds in the service. A useful first experiment is to replay the same delayed response against all four services and check what each recipient actually receives.

Firecrawl timed out on Samsung Korea and returned a challenge on Science. Both linked pages were read with the built-in browser fetch. Firecrawl returned the other three pages.
