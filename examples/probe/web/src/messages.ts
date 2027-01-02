/** What a person reads for a code of the API. */
const MESSAGES: Record<string, string> = {
  empty: '메모를 적어 주세요.',
  'too-long': '메모가 너무 길어요. 10,000자까지 저장할 수 있어요.',
  changed: '다른 곳에서 메모가 바뀌었어요. 쓴 내용을 복사한 뒤 새로고침하세요.',
  busy: '이 메모를 요약하고 있어요. 잠시 뒤에 다시 시도하세요.',
  'no-summary': '요약을 만들지 못했어요. 메모는 그대로 있어요. 다시 시도해 보세요.',
  'sign-in': '로그인이 필요해요. 쓰던 내용이 있으면 복사한 뒤 다시 로그인하세요.',
  forbidden: '이 계정으로는 들어갈 수 없어요. 관리자에게 문의하세요.',
  limited: '요청이 너무 많아요. 1분 뒤에 다시 시도하세요.',
  unavailable: '지금은 연결할 수 없어요. 잠시 뒤에 다시 시도하세요.',
  // Only after a save. The API keeps the request id, so a second try saves once.
  unconfirmed: '저장됐는지 확인하지 못했어요. 다시 저장해도 한 번만 저장돼요.',
};

export function message(code: string): string {
  return MESSAGES[code] ?? '문제가 생겼어요. 잠시 뒤에 다시 시도하세요.';
}
