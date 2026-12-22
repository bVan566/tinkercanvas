//! Forecasts and place names from WeatherAPI.com. Each request carries the API
//! key and the place the user chose, nothing else. The free plan asks for a
//! "Powered by WeatherAPI.com" credit, which the widget shows.

use super::http;
use serde_json::Value;

const HOST: &str = "api.weatherapi.com";

#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub name: String,
    pub latitude: f64,
    pub longitude: f64,
}

/// What to draw for a condition. The numbers are those of `ui/forecast.slint`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sky {
    Clear = 0,
    Partly = 1,
    Cloudy = 2,
    Fog = 3,
    Rain = 4,
    Snow = 5,
    Thunder = 6,
}

impl Sky {
    /// From WeatherAPI's condition codes.
    fn from_code(code: u64) -> Self {
        match code {
            1000 => Sky::Clear,
            1003 => Sky::Partly,
            1030 | 1135 | 1147 => Sky::Fog,
            1087 | 1273..=1282 => Sky::Thunder,
            1066 | 1069 | 1114 | 1117 | 1204..=1237 | 1249..=1264 => Sky::Snow,
            1063 | 1072 | 1150..=1201 | 1240..=1246 => Sky::Rain,
            _ => Sky::Cloudy,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Day {
    /// Year, month, day at the place.
    pub date: (u16, u16, u16),
    pub condition: String,
    pub sky: Sky,
    pub high: f64,
    pub low: f64,
    /// Chance of rain or snow, whichever is higher, in percent.
    pub precipitation: Option<u8>,
}

/// Temperatures in degrees Celsius; the widget converts.
#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    pub temperature: f64,
    pub condition: String,
    pub sky: Sky,
    pub night: bool,
    /// Today first: five, or as many as the user's WeatherAPI plan has.
    pub days: Vec<Day>,
}

/// Places matching a name or postcode, best first; at most five.
pub fn search(key: &str, name: &str) -> Result<Vec<Place>, String> {
    let path = format!("/v1/search.json?key={}&q={}", encode(key), encode(name.trim()));
    let body = call(&path).map_err(|e| format!("couldn't look up “{}”: {e}", name.trim()))?;
    let found = places(&body);
    if found.is_empty() { Err(format!("no place called “{}” was found", name.trim())) } else { Ok(found) }
}

pub fn find(key: &str, name: &str) -> Result<Place, String> {
    search(key, name).map(|mut p| p.remove(0))
}

/// Whether WeatherAPI accepts the key, by one small request.
pub fn check_key(key: &str) -> Result<(), String> {
    call(&format!("/v1/search.json?key={}&q=London", encode(key))).map(drop)
}

pub fn fetch(key: &str, latitude: f64, longitude: f64) -> Result<Report, String> {
    let path = format!("/v1/forecast.json?key={}&q={latitude:.4},{longitude:.4}&days=5&aqi=no&alerts=no", encode(key));
    let body = call(&path)?;
    report(&body).ok_or_else(|| "the weather service's answer could not be read".into())
}

fn call(path: &str) -> Result<String, String> {
    let r = http::get(HOST, path)?;
    if r.status == 200 { Ok(r.body) } else { Err(refusal(r.status, &r.body)) }
}

/// Why WeatherAPI turned a request down, in words the widget can show.
fn refusal(status: u32, body: &str) -> String {
    let code = serde_json::from_str::<Value>(body).ok().and_then(|v| v.get("error")?.get("code")?.as_u64());
    match code {
        Some(1002) => "no WeatherAPI key is set".into(),
        Some(2006) => "the WeatherAPI key was not accepted".into(),
        Some(2007) => "the WeatherAPI key's monthly allowance is used up".into(),
        Some(2008) => "the WeatherAPI key has been disabled".into(),
        Some(2009) => "the WeatherAPI plan does not include this".into(),
        Some(1006) => "WeatherAPI has no place there".into(),
        _ => format!("the weather service answered {status}"),
    }
}

fn places(body: &str) -> Vec<Place> {
    let Ok(Value::Array(list)) = serde_json::from_str::<Value>(body) else { return Vec::new() };
    let mut out: Vec<Place> = list.iter().filter_map(place).collect();
    out.dedup_by(|a, b| a.name == b.name);
    out.truncate(5);
    out
}

fn place(r: &Value) -> Option<Place> {
    let mut name = r.get("name")?.as_str()?.trim().to_owned();
    let country = match r.get("country").and_then(Value::as_str).unwrap_or("").trim() {
        "United States of America" => "USA",
        "United Kingdom" => "UK",
        other => other,
    };
    // A region tells apart places of the same name, as Portland, Oregon and Maine.
    let region = r.get("region").and_then(Value::as_str).unwrap_or("").trim();
    if !region.is_empty() && !name.contains(region) {
        name = format!("{name}, {region}");
    }
    if !country.is_empty() && !name.contains(country) {
        name = format!("{name}, {country}");
    }
    Some(Place { name, latitude: r.get("lat")?.as_f64()?, longitude: r.get("lon")?.as_f64()? })
}

fn report(body: &str) -> Option<Report> {
    let v: Value = serde_json::from_str(body).ok()?;
    let current = v.get("current")?;
    let days = v
        .get("forecast")?
        .get("forecastday")?
        .as_array()?
        .iter()
        .map_while(|d| {
            let mut parts = d.get("date")?.as_str()?.split('-').map(|p| p.parse::<u16>().ok());
            let day = d.get("day")?;
            let chance = |key: &str| match day.get(key)? {
                Value::Number(n) => n.as_u64(),
                Value::String(s) => s.trim().parse().ok(),
                _ => None,
            };
            let precipitation = match (chance("daily_chance_of_rain"), chance("daily_chance_of_snow")) {
                (None, None) => None,
                (a, b) => Some(a.unwrap_or(0).max(b.unwrap_or(0)).min(100) as u8),
            };
            Some(Day {
                date: (parts.next()??, parts.next()??, parts.next()??),
                condition: condition(day)?,
                sky: sky(day),
                high: day.get("maxtemp_c")?.as_f64()?,
                low: day.get("mintemp_c")?.as_f64()?,
                precipitation,
            })
        })
        .collect::<Vec<_>>();
    (!days.is_empty()).then_some(())?;
    Some(Report {
        temperature: current.get("temp_c")?.as_f64()?,
        condition: condition(current)?,
        sky: sky(current),
        night: current.get("is_day").and_then(Value::as_u64) == Some(0),
        days,
    })
}

fn sky(v: &Value) -> Sky {
    Sky::from_code(v.get("condition").and_then(|c| c.get("code")?.as_u64()).unwrap_or_default())
}

/// WeatherAPI writes conditions as "Partly Cloudy" or "Patchy rain nearby ";
/// shown as "Partly cloudy" and "Patchy rain nearby".
fn condition(v: &Value) -> Option<String> {
    let text = v.get("condition")?.get("text")?.as_str()?.trim().to_lowercase();
    let mut c = text.chars();
    Some(c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default())
}

/// "59.91, 10.75" typed in place of a name.
pub fn coordinates(text: &str) -> Option<(f64, f64)> {
    let mut parts = text.split([',', ' ', ';']).filter(|p| !p.is_empty()).map(|p| p.parse::<f64>().ok());
    let (latitude, longitude) = (parts.next()??, parts.next()??);
    (parts.next().is_none() && (-90.0..=90.0).contains(&latitude) && (-180.0..=180.0).contains(&longitude))
        .then_some((latitude, longitude))
}

fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_and_forecasts_are_read() {
        let found = r#"[{"id":2801268,"name":"Oslo","region":"Oslo","country":"Norway","lat":59.91,"lon":10.75,"url":"oslo-oslo-norway"}]"#;
        assert_eq!(places(found), vec![Place { name: "Oslo, Norway".into(), latitude: 59.91, longitude: 10.75 }]);
        let two = r#"[{"name":"Portland","region":"Oregon","country":"United States of America","lat":45.52,"lon":-122.68},
            {"name":"Portland","region":"Maine","country":"United States of America","lat":43.66,"lon":-70.26}]"#;
        let names: Vec<_> = places(two).into_iter().map(|p| p.name).collect();
        assert_eq!(names, ["Portland, Oregon, USA", "Portland, Maine, USA"]);
        assert!(places("[]").is_empty());
        let body = r#"{"location":{"name":"Oslo"},
            "current":{"temp_c":-3.4,"is_day":0,"condition":{"text":"Light snow","code":1213}},
            "forecast":{"forecastday":[
              {"date":"2026-12-16","day":{"maxtemp_c":-1.0,"mintemp_c":-6.2,"daily_chance_of_rain":10,
                "daily_chance_of_snow":80,"condition":{"text":"Patchy snow nearby ","code":1066}}},
              {"date":"2026-12-17","day":{"maxtemp_c":2.5,"mintemp_c":-2.0,"daily_chance_of_rain":"40",
                "condition":{"text":"Partly Cloudy ","code":1003}}},
              {"date":"2026-12-18","day":{"maxtemp_c":3.0,"mintemp_c":0.0,"condition":{"text":"Overcast"}}}]}}"#;
        let r = report(body).unwrap();
        assert_eq!((r.temperature, r.condition.as_str(), r.days.len()), (-3.4, "Light snow", 3));
        assert_eq!(
            r.days[0],
            Day {
                date: (2026, 12, 16),
                condition: "Patchy snow nearby".into(),
                sky: Sky::Snow,
                high: -1.0,
                low: -6.2,
                precipitation: Some(80)
            }
        );
        assert_eq!((r.days[1].condition.as_str(), r.days[1].precipitation), ("Partly cloudy", Some(40)));
        assert_eq!(r.days[2].precipitation, None);
        assert_eq!((r.sky, r.night), (Sky::Snow, true));
        assert_eq!((r.days[1].sky, r.days[2].sky), (Sky::Partly, Sky::Cloudy)); // the last has no code
        assert_eq!(report("<html>busy</html>"), None);
    }

    #[test]
    fn refusals_are_explained() {
        let body = |code: u32| format!(r#"{{"error":{{"code":{code},"message":"..."}}}}"#);
        assert_eq!(refusal(401, &body(1002)), "no WeatherAPI key is set");
        assert_eq!(refusal(401, &body(2006)), "the WeatherAPI key was not accepted");
        assert_eq!(refusal(403, &body(2007)), "the WeatherAPI key's monthly allowance is used up");
        assert_eq!(refusal(502, "<html>"), "the weather service answered 502");
    }

    #[test]
    fn typed_locations_are_understood() {
        assert_eq!(coordinates("59.91, 10.75"), Some((59.91, 10.75)));
        assert_eq!(coordinates("-33.87 151.21"), Some((-33.87, 151.21)));
        assert_eq!(coordinates("Oslo"), None);
        assert_eq!(coordinates("95, 10"), None);
        assert_eq!(encode("São Paulo"), "S%C3%A3o%20Paulo");
    }
}
