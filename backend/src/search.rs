//! Finds aircraft by callsign, registration or ICAO address, as a person types them. Also
//! reads a flight number with the airline's IATA code, such as FR1234, as the callsign the
//! airline's ICAO code gives, RYR1234. Pure, so it is tested natively.

use std::sync::LazyLock;

use crate::model::Icao;

/// The longest key kept, in bytes. Callsigns have at most 8 characters, registrations about 10.
pub const KEY_MAX: usize = 16;

/// The uppercase ASCII letters and digits of a value, in order, with everything else left
/// out, so "EC-MXV", "ec mxv" and "ECMXV" are one key. Cut at `KEY_MAX` bytes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Key {
    len: u8,
    buf: [u8; KEY_MAX],
}

impl Key {
    const EMPTY: Key = Key { len: 0, buf: [0; KEY_MAX] };

    pub fn compact(s: &str) -> Key {
        let mut k = Key::EMPTY;
        let mut n = 0;
        for &b in s.as_bytes() {
            if b.is_ascii_alphanumeric() {
                if n == KEY_MAX {
                    break;
                }
                k.buf[n] = b.to_ascii_uppercase();
                n += 1;
            }
        }
        k.len = n as u8;
        k
    }

    fn icao(icao: Icao) -> Key {
        const HEX: &[u8; 16] = b"0123456789ABCDEF";
        let mut k = Key::EMPTY;
        k.extend((0..6).rev().map(|i| HEX[((icao.0 >> (4 * i)) & 0xf) as usize]));
        k
    }

    fn extend(&mut self, bytes: impl IntoIterator<Item = u8>) {
        for b in bytes {
            if usize::from(self.len) == KEY_MAX {
                return;
            }
            self.buf[usize::from(self.len)] = b;
            self.len += 1;
        }
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.buf[..usize::from(self.len)]
    }

    pub fn as_str(&self) -> &str {
        std::str::from_utf8(self.as_bytes()).unwrap_or("")
    }

    pub fn len(&self) -> usize {
        usize::from(self.len)
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// A callsign with its number's leading zeros dropped, as VRS standing data normalises
    /// callsigns: IBE0317 is IBE317. Only a callsign of three letters and then a digit has a
    /// number. A number of only zeros, or of zeros and then letters, keeps one zero: IBE0000
    /// is IBE0 and IBE00AB is IBE0AB.
    fn canon(&self) -> Key {
        let b = self.as_bytes();
        if b.len() < 4 || !b[..3].iter().all(u8::is_ascii_uppercase) || b[3] != b'0' {
            return *self;
        }
        let rest = &b[3..];
        let rest = &rest[rest.iter().take_while(|&&c| c == b'0').count()..];
        let mut k = Key::EMPTY;
        k.extend(b[..3].iter().copied());
        if rest.first().is_none_or(|c| !c.is_ascii_digit()) {
            k.extend(*b"0");
        }
        k.extend(rest.iter().copied());
        k
    }
}

/// How a value matched, best first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Tier {
    Exact,
    Prefix,
    /// Only for a typed query of 3 or more letters and digits.
    Contains,
}

impl Tier {
    pub fn name(self) -> &'static str {
        match self {
            Tier::Exact => "exact",
            Tier::Prefix => "prefix",
            Tier::Contains => "contains",
        }
    }
}

/// Which value matched, in the order results are listed.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Field {
    Callsign,
    Reg,
    Icao,
}

impl Field {
    pub fn name(self) -> &'static str {
        match self {
            Field::Callsign => "callsign",
            Field::Reg => "reg",
            Field::Icao => "icao",
        }
    }
}

/// Each comparison looks at the first byte before the rest, which turns away nearly every
/// aircraft without a call to `memcmp`.
fn tier(value: &[u8], needle: &[u8], contains: bool) -> Option<Tier> {
    let first = needle.first()?;
    if value.first() == Some(first) && value.starts_with(needle) {
        Some(if value.len() == needle.len() { Tier::Exact } else { Tier::Prefix })
    } else if contains && needle.len() >= 3 && value.windows(needle.len()).any(|w| w[0] == *first && w == needle) {
        Some(Tier::Contains)
    } else {
        None
    }
}

/// A callsign as typed, and with its number's zeros dropped.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Needle {
    compact: Key,
    canon: Key,
    /// Zeros were typed at the start of the number.
    padded: bool,
}

impl Needle {
    fn new(compact: Key) -> Needle {
        let canon = compact.canon();
        Needle { compact, canon, padded: canon != compact }
    }

    /// Zeros in the number count as nothing for an exact match, so IBE317 finds IBE0317 and
    /// the reverse. A prefix ignores them only when none were typed: IBE31 may become
    /// IBE317, which is IBE0317, but IBE03 goes on as typed.
    fn callsign(&self, cs: &Callsign, contains: bool) -> Option<Tier> {
        if cs.canon == self.canon {
            return Some(Tier::Exact);
        }
        let typed = tier(cs.compact.as_bytes(), self.compact.as_bytes(), contains);
        match typed {
            Some(Tier::Exact | Tier::Prefix) => typed,
            _ if !self.padded && tier(cs.canon.as_bytes(), self.canon.as_bytes(), false).is_some() => {
                Some(Tier::Prefix)
            }
            _ => typed,
        }
    }
}

#[derive(Clone, Debug)]
struct Callsign {
    compact: Key,
    canon: Key,
}

/// The values of one aircraft that a query is matched against. The tracker keeps them with
/// each aircraft and builds them again when a feed changes its callsign or registration, so
/// a search does not build 20,000 of them.
#[derive(Clone, Debug)]
pub struct Names {
    callsign: Option<Callsign>,
    reg: Option<Key>,
    icao: Key,
}

impl Names {
    pub fn new(callsign: Option<&str>, reg: Option<&str>, icao: Icao) -> Names {
        let callsign = callsign
            .map(Key::compact)
            .filter(|k| !k.is_empty())
            .map(|compact| Callsign { compact, canon: compact.canon() });
        let reg = reg.map(Key::compact).filter(|k| !k.is_empty());
        Names { callsign, reg, icao: Key::icao(icao) }
    }

    /// The value a match was on.
    pub fn value(&self, field: Field) -> Key {
        match field {
            Field::Callsign => self.callsign.as_ref().map_or(Key::EMPTY, |c| c.compact),
            Field::Reg => self.reg.unwrap_or(Key::EMPTY),
            Field::Icao => self.icao,
        }
    }
}

/// One airline of VRS standing data with both codes.
#[derive(PartialEq, Debug)]
pub struct Airline {
    pub iata: &'static str,
    pub icao: &'static str,
    pub name: &'static str,
}

/// From `data/airlines.tsv`, which `scripts/update-airlines.sh` builds.
static AIRLINES: LazyLock<Vec<Airline>> = LazyLock::new(|| {
    include_str!("../data/airlines.tsv")
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| {
            let mut p = l.splitn(3, '\t');
            Some(Airline { iata: p.next()?, icao: p.next()?, name: p.next()? })
        })
        .collect()
});

pub fn airlines() -> &'static [Airline] {
    &AIRLINES
}

/// The callsign of one airline that a flight number with an IATA code stands for.
#[derive(Clone, PartialEq, Debug)]
pub struct Flight {
    needle: Needle,
    pub airline: &'static Airline,
}

impl Flight {
    /// The callsign as the number was typed, zeros included: FR0123 is RYR0123.
    pub fn callsign(&self) -> &str {
        self.needle.compact.as_str()
    }
}

/// The airlines a query names, by an IATA code or by the ICAO code at the start of a
/// callsign. `airline` is `None` for an ICAO code that VRS does not list with an IATA code.
#[derive(Clone, PartialEq, Debug)]
pub struct Named {
    pub icao: [u8; 3],
    pub airline: Option<&'static Airline>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Query {
    typed: Needle,
    /// The callsigns a flight number with an IATA code stands for, one per airline with that
    /// code. IATA codes are not unique: BA is British Airways and its shuttle.
    pub flights: Vec<Flight>,
    pub named: Vec<Named>,
}

/// Splits a flight number such as FR1234, U21234 or FR0123 into its IATA code and its
/// number. The number is 1 to 4 digits after leading zeros, then at most 2 letters.
fn iata_flight(k: &[u8]) -> Option<(&[u8], &[u8])> {
    if k.len() < 3 {
        return None;
    }
    let (code, number) = k.split_at(2);
    let letter = |c: u8| c.is_ascii_uppercase();
    let digit = |c: u8| c.is_ascii_digit();
    let code_ok = (letter(code[0]) || digit(code[0])) && (letter(code[1]) || digit(code[1]));
    if !code_ok || (digit(code[0]) && digit(code[1])) || !digit(number[0]) {
        return None;
    }
    let digits = number.iter().take_while(|&&c| digit(c)).count();
    let letters = &number[digits..];
    let significant = number[..digits].iter().skip_while(|&&c| c == b'0').count();
    (significant <= 4 && letters.len() <= 2 && letters.iter().all(|&c| letter(c))).then_some((code, number))
}

impl Query {
    pub fn parse(q: &str) -> Result<Query, &'static str> {
        let n = q.bytes().filter(u8::is_ascii_alphanumeric).count();
        if n < 2 {
            return Err("q must have at least 2 letters or digits");
        }
        if n > KEY_MAX {
            return Err("q must have at most 16 letters or digits");
        }
        let typed = Key::compact(q);
        let flights: Vec<Flight> = iata_flight(typed.as_bytes())
            .map(|(code, number)| {
                airlines()
                    .iter()
                    .filter(|a| a.iata.as_bytes() == code)
                    .map(|airline| {
                        let mut k = Key::compact(airline.icao);
                        k.extend(number.iter().copied());
                        Flight { needle: Needle::new(k), airline }
                    })
                    .collect()
            })
            .unwrap_or_default();
        let mut named: Vec<Named> = Vec::new();
        let b = typed.as_bytes();
        if b.len() >= 4 && b[..3].iter().all(u8::is_ascii_uppercase) && b[3].is_ascii_digit() {
            let icao = [b[0], b[1], b[2]];
            named.push(Named { icao, airline: airlines().iter().find(|a| a.icao.as_bytes() == icao) });
        }
        for f in &flights {
            let icao: [u8; 3] = f.airline.icao.as_bytes().try_into().unwrap_or([0; 3]);
            if !named.iter().any(|n| n.icao == icao) {
                named.push(Named { icao, airline: Some(f.airline) });
            }
        }
        Ok(Query { typed: Needle::new(typed), flights, named })
    }

    /// The query as matched: letters and digits only, in upper case.
    pub fn typed(&self) -> &str {
        self.typed.compact.as_str()
    }

    /// The best match on one aircraft, if any.
    pub fn find(&self, names: &Names) -> Option<Found> {
        let typed = &self.typed;
        let on_typed = [
            names.callsign.as_ref().and_then(|cs| typed.callsign(cs, true)).map(|t| (t, Field::Callsign)),
            names.reg.and_then(|reg| tier(reg.as_bytes(), typed.compact.as_bytes(), true)).map(|t| (t, Field::Reg)),
            tier(names.icao.as_bytes(), typed.compact.as_bytes(), true).map(|t| (t, Field::Icao)),
        ];
        let typed_best = on_typed.into_iter().flatten().min().map(|(tier, field)| Found { tier, via: None, field });
        let flight_best = names.callsign.as_ref().and_then(|cs| {
            self.flights
                .iter()
                .enumerate()
                .filter_map(|(i, f)| f.needle.callsign(cs, false).map(|tier| (tier, i)))
                .min()
                .map(|(tier, i)| Found { tier, via: Some(i), field: Field::Callsign })
        });
        typed_best.into_iter().chain(flight_best).min_by_key(Found::rank)
    }
}

/// How one aircraft matched. `via` indexes `Query::flights` when the match was on a flight
/// number's callsign rather than on the query as typed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Found {
    pub tier: Tier,
    pub via: Option<usize>,
    pub field: Field,
}

impl Found {
    /// Lower is better: the tier, then a match on the query as typed, so a typed hex that
    /// is also read as a flight number lists the aircraft with that address first.
    pub fn rank(&self) -> (Tier, bool, Field) {
        (self.tier, self.via.is_some(), self.field)
    }
}

/// How many aircraft an airline has on the air now, and how many of them send a callsign
/// that ends in letters, such as RYR7RY. Such a callsign is not the number on the ticket.
#[derive(Clone, PartialEq, Debug)]
pub struct AirlineCount {
    pub icao: [u8; 3],
    pub airline: Option<&'static Airline>,
    pub live: u32,
    pub alphanumeric: u32,
    /// The first alphanumeric callsign in alphabetical order.
    pub example: Option<Key>,
}

impl Query {
    pub fn airline_counts(&self) -> Vec<AirlineCount> {
        self.named
            .iter()
            .map(|n| AirlineCount { icao: n.icao, airline: n.airline, live: 0, alphanumeric: 0, example: None })
            .collect()
    }
}

/// Counts one aircraft's callsign, if it is one of the airlines' codes, digits, and perhaps
/// letters after them, and `live` says the aircraft is on the air. `live` is asked last, as
/// it reads more of the aircraft.
pub fn count_callsign(counts: &mut [AirlineCount], names: &Names, live: impl FnOnce() -> bool) {
    let Some(cs) = &names.callsign else { return };
    let b = cs.compact.as_bytes();
    if b.len() < 4 {
        return;
    }
    let Some(count) = counts.iter_mut().find(|c| b[..3] == c.icao) else { return };
    let digits = b[3..].iter().take_while(|c| c.is_ascii_digit()).count();
    let letters = &b[3 + digits..];
    if digits == 0 || !letters.iter().all(u8::is_ascii_uppercase) || !live() {
        return;
    }
    count.live += 1;
    if !letters.is_empty() {
        count.alphanumeric += 1;
        if count.example.is_none_or(|e| cs.compact.as_bytes() < e.as_bytes()) {
            count.example = Some(cs.compact);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(callsign: &str, reg: &str, icao: u32) -> Names {
        Names::new(Some(callsign).filter(|s| !s.is_empty()), Some(reg).filter(|s| !s.is_empty()), Icao(icao))
    }

    fn found(q: &str, n: &Names) -> Option<(Tier, Field, Option<&'static str>)> {
        let query = Query::parse(q).unwrap();
        query.find(n).map(|f| (f.tier, f.field, f.via.map(|i| query.flights[i].airline.icao)))
    }

    #[test]
    fn keys_ignore_case_spaces_and_hyphens() {
        assert_eq!(Key::compact("ec-mxv").as_str(), "ECMXV");
        assert_eq!(Key::compact(" FR 1234 ").as_str(), "FR1234");
        assert_eq!(Key::compact("Zürich").as_str(), "ZRICH");
        assert_eq!(Key::compact("ABCDEFGHIJKLMNOPQRSTUVWXYZ").len(), KEY_MAX);
        assert_eq!(Key::icao(Icao(0x4ca7b5)).as_str(), "4CA7B5");
        assert_eq!(Key::icao(Icao(0xab)).as_str(), "0000AB");
    }

    #[test]
    fn zeros_in_a_callsign_number_count_as_nothing() {
        let canon = |s: &str| Key::compact(s).canon().as_str().to_string();
        assert_eq!(canon("IBE0317"), "IBE317");
        assert_eq!(canon("IBE317"), "IBE317");
        assert_eq!(canon("IBE04BH"), "IBE4BH");
        assert_eq!(canon("IBE0000"), "IBE0");
        assert_eq!(canon("IBE00AB"), "IBE0AB");
        assert_eq!(canon("N0123"), "N0123", "not three letters and a number");
        assert_eq!(canon("RYR"), "RYR");

        let iberia = names("IBE0317", "EC-MXV", 0x3424d2);
        assert_eq!(found("IBE317", &iberia), Some((Tier::Exact, Field::Callsign, None)));
        assert_eq!(found("ibe 0317", &iberia), Some((Tier::Exact, Field::Callsign, None)));
        assert_eq!(found("IBE00317", &iberia), Some((Tier::Exact, Field::Callsign, None)));
        let unpadded = names("IBE317", "", 0x3424d2);
        assert_eq!(found("IBE0317", &unpadded), Some((Tier::Exact, Field::Callsign, None)));
        // A prefix without typed zeros may grow into the padded callsign, one with them may not.
        assert_eq!(found("IBE31", &iberia), Some((Tier::Prefix, Field::Callsign, None)));
        assert_eq!(found("IBE03", &iberia), Some((Tier::Prefix, Field::Callsign, None)));
        assert_eq!(found("IBE03", &names("IBE3170", "", 1)), None);
        assert_eq!(found("IBE32", &iberia), None);
    }

    #[test]
    fn exact_then_prefix_then_contains_on_each_field() {
        let baw = names("BAW5GU", "G-EUYK", 0x40649f);
        assert_eq!(found("baw5gu", &baw), Some((Tier::Exact, Field::Callsign, None)));
        assert_eq!(found("BAW5", &baw), Some((Tier::Prefix, Field::Callsign, None)));
        assert_eq!(found("W5G", &baw), Some((Tier::Contains, Field::Callsign, None)));
        assert_eq!(found("W5", &baw), None, "contains needs 3 letters or digits");
        assert_eq!(found("G-EUYK", &baw), Some((Tier::Exact, Field::Reg, None)));
        assert_eq!(found("geuyk", &baw), Some((Tier::Exact, Field::Reg, None)));
        assert_eq!(found("G-EU", &baw), Some((Tier::Prefix, Field::Reg, None)));
        assert_eq!(found("UYK", &baw), Some((Tier::Contains, Field::Reg, None)));
        assert_eq!(found("40649F", &baw), Some((Tier::Exact, Field::Icao, None)));
        assert_eq!(found("4064", &baw), Some((Tier::Prefix, Field::Icao, None)));
        assert_eq!(found("649", &baw), Some((Tier::Contains, Field::Icao, None)));
        assert_eq!(found("BAW6", &baw), None);
        // The best field wins: a callsign that is also the registration.
        let ga = names("N525TM", "N525TM", 0xa1b2c3);
        assert_eq!(found("N525TM", &ga), Some((Tier::Exact, Field::Callsign, None)));
        assert_eq!(found("N525", &names("", "N525TM", 0xa1b2c3)), Some((Tier::Prefix, Field::Reg, None)));
    }

    #[test]
    fn a_flight_number_with_an_iata_code_finds_the_icao_callsign() {
        let ryr = names("RYR1234", "9H-QAA", 0x4d2217);
        for q in ["FR1234", "FR 1234", "fr1234", "FR-1234", "FR01234"] {
            assert_eq!(found(q, &ryr), Some((Tier::Exact, Field::Callsign, Some("RYR"))), "{q}");
        }
        assert_eq!(found("FR12", &ryr), Some((Tier::Prefix, Field::Callsign, Some("RYR"))));
        assert_eq!(found("FR1235", &ryr), None);
        // The typed ICAO callsign still works, and IB3170 finds a zero-padded callsign.
        assert_eq!(found("RYR1234", &ryr), Some((Tier::Exact, Field::Callsign, None)));
        assert_eq!(found("IB317", &names("IBE0317", "", 1)), Some((Tier::Exact, Field::Callsign, Some("IBE"))));
        assert_eq!(found("IB 3170", &names("IBE3170", "", 1)), Some((Tier::Exact, Field::Callsign, Some("IBE"))));
        // A code with a digit, and a code shared by two airlines: every airline is tried.
        assert_eq!(found("U2 1234", &names("EZY1234", "", 1)), Some((Tier::Exact, Field::Callsign, Some("EZY"))));
        let ba = Query::parse("ba 117").unwrap();
        let tried: Vec<&str> = ba.flights.iter().map(|f| f.needle.compact.as_str()).collect();
        assert_eq!(tried, ["BAW117", "SHT117"]);
        assert_eq!(found("BA117", &names("SHT117", "", 1)), Some((Tier::Exact, Field::Callsign, Some("SHT"))));
        // An alphanumeric callsign is not the flight number, so it is not found by one.
        assert_eq!(found("BA117", &names("BAW5GU", "", 1)), None);
        // Only a flight number is read: a code, then 1 to 4 digits, then at most 2 letters.
        for q in ["FR", "FRX123", "FR12345", "FR123ABC", "12345"] {
            assert_eq!(Query::parse(q).unwrap().flights, [], "{q}");
        }
        assert_eq!(Query::parse("FR123A").unwrap().flights.len(), 1);
    }

    #[test]
    fn a_typed_address_comes_before_a_flight_number_it_also_reads_as() {
        // 3C is an IATA code, so 3C6589 is also a flight number.
        let q = Query::parse("3C6589").unwrap();
        assert!(!q.flights.is_empty());
        let by_hex = q.find(&names("", "", 0x3c6589)).unwrap();
        let callsign = format!("{}6589", q.flights[0].airline.icao);
        let by_flight = q.find(&names(&callsign, "", 1)).unwrap();
        assert_eq!((by_hex.tier, by_hex.field, by_hex.via), (Tier::Exact, Field::Icao, None));
        assert_eq!(by_flight.via, Some(0));
        assert!(by_hex.rank() < by_flight.rank());
    }

    #[test]
    fn queries_must_have_two_to_sixteen_letters_or_digits() {
        assert_eq!(Query::parse(" - ").unwrap_err(), "q must have at least 2 letters or digits");
        assert_eq!(Query::parse("a").unwrap_err(), "q must have at least 2 letters or digits");
        assert_eq!(Query::parse("abcdefghijklmnopq").unwrap_err(), "q must have at most 16 letters or digits");
        assert_eq!(Query::parse("G-").unwrap_err(), "q must have at least 2 letters or digits");
        assert_eq!(Query::parse("ab").unwrap().typed(), "AB");
    }

    #[test]
    fn airlines_named_by_a_query_count_their_alphanumeric_callsigns() {
        let q = Query::parse("FR1234").unwrap();
        let mut counts = q.airline_counts();
        assert_eq!(counts.len(), 1);
        assert_eq!(counts[0].airline.map(|a| a.name), Some("Ryanair"));
        for cs in ["RYR1234", "RYR7RY", "RYR12AB", "RYR", "RYRX12", "EZY12AB", "RYR12A3"] {
            count_callsign(&mut counts, &names(cs, "", 1), || true);
            count_callsign(&mut counts, &names(cs, "", 1), || false);
        }
        let c = &counts[0];
        assert_eq!((c.live, c.alphanumeric, c.example.map(|k| k.as_str().to_string())), (3, 2, Some("RYR12AB".into())));

        // A typed ICAO callsign names its airline, listed or not.
        let named: Vec<String> =
            Query::parse("RYR12").unwrap().named.iter().map(|n| n.airline.unwrap().name.into()).collect();
        assert_eq!(named, ["Ryanair"]);
        let unlisted = &Query::parse("LXJ401").unwrap().named;
        assert_eq!((unlisted[0].icao, unlisted[0].airline), (*b"LXJ", None));
        assert_eq!(Query::parse("G-EUYK").unwrap().named, []);
    }

    #[test]
    fn the_airline_table_reads_whole() {
        let all = airlines();
        assert!(all.len() > 1_000, "{}", all.len());
        assert!(all.iter().all(|a| a.iata.len() == 2 && a.icao.len() == 3 && !a.name.is_empty()));
        assert!(all.contains(&Airline { iata: "IB", icao: "IBE", name: "Iberia Airlines" }));
    }
}
