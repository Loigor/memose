/** What settings says about a saved token or key, on every tab that has one. */

/**
 * `inPlaintext` is true when the system keychain did not take the value and it is in `memose.db`
 * instead. The user has to know, because then anyone who can read that file can read the value.
 */
export function savedSecret(name: "token" | "key", computer: string, inPlaintext: boolean): string {
  const saved = `A ${name} is saved on ${computer}.`;
  if (!inPlaintext) {
    return saved;
  }
  return `${saved} The system keychain could not be used, so the ${name} is stored without encryption in the Memose database. Memose tries the keychain again each time it starts.`;
}
