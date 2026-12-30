//! Golden values generated from the Python reference engine
//! (books/ryu-an/engine/physics/cataclysms/physics.py) for the shared
//! cataclysm physics. Regenerate with a small script calling each Python
//! function at the inputs below; tolerance is relative 1e-9, or absolute 1e-15 (Rust's
//! norm_cdf keeps far-tail values such as 9e-22 that Python's erf form rounds to 0).
use super::sky::Fuel;
use super::volcano::RoofClass;
use super::*;
use we_planet::ChannelLaw;

fn close(bad: &mut Vec<String>, got: f64, want: f64, what: &str) {
    let tol = 1e-9 * want.abs().max(1e-300);
    if !((got - want).abs() <= tol || (got - want).abs() <= 1e-15 || got == want) {
        bad.push(format!("{what}: rust {got} vs python {want}"));
    }
}

#[test]
fn physics_matches_python_reference() {
    let mut bad: Vec<String> = Vec::new();
    close(
        &mut bad,
        quake::moment_from_mw(5.0),
        39810717055349860.0,
        "moment_from_mw[5]",
    );
    close(
        &mut bad,
        quake::energy_from_mw(5.0),
        1995262314968.8828,
        "energy_from_mw[5]",
    );
    close(
        &mut bad,
        quake::rupture_length_km(5.0),
        2.805433637951713,
        "rupture_length_km[5]",
    );
    close(
        &mut bad,
        quake::rupture_width_km(5.0),
        7.464487584100663,
        "rupture_width_km[5]",
    );
    close(
        &mut bad,
        quake::mean_slip_m(5.0),
        0.047526956998082674,
        "mean_slip_m[5]",
    );
    close(
        &mut bad,
        quake::quake_rate_above(5.0),
        1584.891607568711,
        "quake_rate_above[5]",
    );
    close(
        &mut bad,
        quake::rupture_equivalent_radius_km(5.0),
        2.581814667008373,
        "rupture_equivalent_radius_km[5]",
    );
    close(&mut bad, quake::mmi_at(5.0, 10.0), 7.0, "mmi_at[5,10]");
    close(
        &mut bad,
        tsunami::quake_tsunami_coast_m(5.0, 10.0, 4000.0),
        0.03977594288525687,
        "quake_tsunami_coast_m[5,10,4000]",
    );
    close(&mut bad, quake::mmi_at(5.0, 100.0), 3.5, "mmi_at[5,100]");
    close(
        &mut bad,
        tsunami::quake_tsunami_coast_m(5.0, 100.0, 4000.0),
        0.012503013970956427,
        "quake_tsunami_coast_m[5,100,4000]",
    );
    close(
        &mut bad,
        quake::mmi_at(5.0, 500.0),
        1.0536049848239344,
        "mmi_at[5,500]",
    );
    close(
        &mut bad,
        tsunami::quake_tsunami_coast_m(5.0, 500.0, 4000.0),
        0.005444381230795876,
        "quake_tsunami_coast_m[5,500,4000]",
    );
    close(
        &mut bad,
        quake::radius_for_mmi(5.0, 7.0),
        10.0,
        "radius_for_mmi[5,7]",
    );
    close(
        &mut bad,
        quake::moment_from_mw(6.5),
        7079457843841402000.0,
        "moment_from_mw[6.5]",
    );
    close(
        &mut bad,
        quake::energy_from_mw(6.5),
        354813389233576.06,
        "energy_from_mw[6.5]",
    );
    close(
        &mut bad,
        quake::rupture_length_km(6.5),
        21.159236852409453,
        "rupture_length_km[6.5]",
    );
    close(
        &mut bad,
        quake::rupture_width_km(6.5),
        25.089961794653988,
        "rupture_width_km[6.5]",
    );
    close(
        &mut bad,
        quake::mean_slip_m(6.5),
        0.3333803580408324,
        "mean_slip_m[6.5]",
    );
    close(
        &mut bad,
        quake::quake_rate_above(6.5),
        50.10981164574543,
        "quake_rate_above[6.5]",
    );
    close(
        &mut bad,
        quake::rupture_equivalent_radius_km(6.5),
        12.999452566162574,
        "rupture_equivalent_radius_km[6.5]",
    );
    close(&mut bad, quake::mmi_at(6.5, 10.0), 9.25, "mmi_at[6.5,10]");
    close(
        &mut bad,
        tsunami::quake_tsunami_coast_m(6.5, 10.0, 4000.0),
        0.7449355486876041,
        "quake_tsunami_coast_m[6.5,10,4000]",
    );
    close(&mut bad, quake::mmi_at(6.5, 100.0), 5.75, "mmi_at[6.5,100]");
    close(
        &mut bad,
        tsunami::quake_tsunami_coast_m(6.5, 100.0, 4000.0),
        0.24086001910317129,
        "quake_tsunami_coast_m[6.5,100,4000]",
    );
    close(
        &mut bad,
        quake::mmi_at(6.5, 500.0),
        3.3036049848239344,
        "mmi_at[6.5,500]",
    );
    close(
        &mut bad,
        tsunami::quake_tsunami_coast_m(6.5, 500.0, 4000.0),
        0.10488141261783542,
        "quake_tsunami_coast_m[6.5,500,4000]",
    );
    close(
        &mut bad,
        quake::radius_for_mmi(6.5, 7.0),
        43.939705607607905,
        "radius_for_mmi[6.5,7]",
    );
    close(
        &mut bad,
        quake::moment_from_mw(8.0),
        1.2589254117941712e21,
        "moment_from_mw[8]",
    );
    close(
        &mut bad,
        quake::energy_from_mw(8.0),
        63095734448019430.0,
        "energy_from_mw[8]",
    );
    close(
        &mut bad,
        quake::rupture_length_km(8.0),
        159.5879147236732,
        "rupture_length_km[8]",
    );
    close(
        &mut bad,
        quake::rupture_width_km(8.0),
        84.33347577642748,
        "rupture_width_km[8]",
    );
    close(
        &mut bad,
        quake::mean_slip_m(8.0),
        2.3385141853688896,
        "mean_slip_m[8]",
    );
    close(
        &mut bad,
        quake::quake_rate_above(8.0),
        1.5355586281958056,
        "quake_rate_above[8]",
    );
    close(
        &mut bad,
        quake::rupture_equivalent_radius_km(8.0),
        65.45232280972347,
        "rupture_equivalent_radius_km[8]",
    );
    close(&mut bad, quake::mmi_at(8.0, 10.0), 11.5, "mmi_at[8,10]");
    close(
        &mut bad,
        tsunami::quake_tsunami_coast_m(8.0, 10.0, 4000.0),
        5.2013339588489735,
        "quake_tsunami_coast_m[8,10,4000]",
    );
    close(&mut bad, quake::mmi_at(8.0, 100.0), 8.0, "mmi_at[8,100]");
    close(
        &mut bad,
        tsunami::quake_tsunami_coast_m(8.0, 100.0, 4000.0),
        4.639965126579973,
        "quake_tsunami_coast_m[8,100,4000]",
    );
    close(
        &mut bad,
        quake::mmi_at(8.0, 500.0),
        5.553604984823934,
        "mmi_at[8,500]",
    );
    close(
        &mut bad,
        tsunami::quake_tsunami_coast_m(8.0, 500.0, 4000.0),
        2.0204519570545596,
        "quake_tsunami_coast_m[8,500,4000]",
    );
    close(
        &mut bad,
        quake::radius_for_mmi(8.0, 7.0),
        193.06977288832496,
        "radius_for_mmi[8,7]",
    );
    close(
        &mut bad,
        quake::moment_from_mw(9.2),
        7.94328234724279e22,
        "moment_from_mw[9.2]",
    );
    close(
        &mut bad,
        quake::energy_from_mw(9.2),
        3981071705534953000.0,
        "energy_from_mw[9.2]",
    );
    close(
        &mut bad,
        quake::rupture_length_km(9.2),
        803.5261221856169,
        "rupture_length_km[9.2]",
    );
    close(
        &mut bad,
        quake::rupture_width_km(9.2),
        222.43339984851087,
        "rupture_width_km[9.2]",
    );
    close(
        &mut bad,
        quake::mean_slip_m(9.2),
        11.110663858599855,
        "mean_slip_m[9.2]",
    );
    close(
        &mut bad,
        quake::quake_rate_above(9.2),
        0.01359779804284722,
        "quake_rate_above[9.2]",
    );
    close(
        &mut bad,
        quake::rupture_equivalent_radius_km(9.2),
        238.52014443155008,
        "rupture_equivalent_radius_km[9.2]",
    );
    close(&mut bad, quake::mmi_at(9.2, 10.0), 12.0, "mmi_at[9.2,10]");
    close(
        &mut bad,
        tsunami::quake_tsunami_coast_m(9.2, 10.0, 4000.0),
        24.187600051072444,
        "quake_tsunami_coast_m[9.2,10,4000]",
    );
    close(
        &mut bad,
        quake::mmi_at(9.2, 100.0),
        9.799999999999999,
        "mmi_at[9.2,100]",
    );
    close(
        &mut bad,
        tsunami::quake_tsunami_coast_m(9.2, 100.0, 4000.0),
        24.187600051072444,
        "quake_tsunami_coast_m[9.2,100,4000]",
    );
    close(
        &mut bad,
        quake::mmi_at(9.2, 500.0),
        7.353604984823933,
        "mmi_at[9.2,500]",
    );
    close(
        &mut bad,
        tsunami::quake_tsunami_coast_m(9.2, 500.0, 4000.0),
        21.540140319641196,
        "quake_tsunami_coast_m[9.2,500,4000]",
    );
    close(
        &mut bad,
        quake::radius_for_mmi(9.2, 7.0),
        630.9573444801923,
        "radius_for_mmi[9.2,7]",
    );
    close(
        &mut bad,
        quake::mmi_death_share(5.0),
        0.0,
        "mmi_death_share[5]",
    );
    close(
        &mut bad,
        quake::mmi_death_share(7.0),
        0.00017782794100389227,
        "mmi_death_share[7]",
    );
    close(
        &mut bad,
        quake::mmi_death_share(9.0),
        0.005623413251903491,
        "mmi_death_share[9]",
    );
    close(
        &mut bad,
        quake::mmi_death_share(11.0),
        0.1778279410038923,
        "mmi_death_share[11]",
    );
    close(
        &mut bad,
        tsunami::shallow_wave_speed(9.80665, 10.0),
        9.90285312422637,
        "shallow_wave_speed[10]",
    );
    close(
        &mut bad,
        tsunami::green_factor(10.0, 10.0),
        1.0,
        "green_factor[10,10]",
    );
    close(
        &mut bad,
        tsunami::shallow_wave_speed(9.80665, 4000.0),
        198.05706248452742,
        "shallow_wave_speed[4000]",
    );
    close(
        &mut bad,
        tsunami::green_factor(4000.0, 10.0),
        4.47213595499958,
        "green_factor[4000,10]",
    );
    close(
        &mut bad,
        tsunami::tsunami_arrival_years(1000.0, 4000.0, 9.80665),
        0.00015999473796348202,
        "tsunami_arrival_years[1000,4000]",
    );
    close(
        &mut bad,
        tsunami::wave_death_share(0.5, 0.0),
        0.0,
        "wave_death_share[0.5,0]",
    );
    close(
        &mut bad,
        tsunami::wave_death_share(0.5, 2.0),
        0.0,
        "wave_death_share[0.5,2]",
    );
    close(
        &mut bad,
        tsunami::wave_death_share(3.0, 0.0),
        0.045,
        "wave_death_share[3,0]",
    );
    close(
        &mut bad,
        tsunami::wave_death_share(3.0, 2.0),
        0.015,
        "wave_death_share[3,2]",
    );
    close(
        &mut bad,
        tsunami::wave_death_share(10.0, 0.0),
        0.15,
        "wave_death_share[10,0]",
    );
    close(
        &mut bad,
        tsunami::wave_death_share(10.0, 2.0),
        0.12,
        "wave_death_share[10,2]",
    );
    close(
        &mut bad,
        tsunami::impact_tsunami_coast_m(5.0, 1000.0, 4000.0),
        7.826237921249265,
        "impact_tsunami_coast_m[5,1000,4000]",
    );
    close(
        &mut bad,
        tsunami::impact_tsunami_coast_m(100.0, 1000.0, 4000.0),
        300.0,
        "impact_tsunami_coast_m[100,1000,4000]",
    );
    close(
        &mut bad,
        volcano::vei_rate_above(2.0),
        0.1,
        "vei_rate_above[2]",
    );
    close(
        &mut bad,
        volcano::vei_volume_km3(2.0),
        0.001,
        "vei_volume_km3[2]",
    );
    close(
        &mut bad,
        volcano::vei_rate_above(4.0),
        0.1,
        "vei_rate_above[4]",
    );
    close(
        &mut bad,
        volcano::vei_volume_km3(4.0),
        0.1,
        "vei_volume_km3[4]",
    );
    close(
        &mut bad,
        volcano::vei_rate_above(6.0),
        0.01,
        "vei_rate_above[6]",
    );
    close(
        &mut bad,
        volcano::vei_volume_km3(6.0),
        10.0,
        "vei_volume_km3[6]",
    );
    close(
        &mut bad,
        volcano::vei_rate_above(8.0),
        0.00002,
        "vei_rate_above[8]",
    );
    close(
        &mut bad,
        volcano::vei_volume_km3(8.0),
        1000.0,
        "vei_volume_km3[8]",
    );
    close(
        &mut bad,
        volcano::eruption_so2_mt(0.1),
        1.0726274856163287,
        "eruption_so2_mt[0.1]",
    );
    close(
        &mut bad,
        volcano::ash_scale_km(0.1),
        9.283177667225559,
        "ash_scale_km[0.1]",
    );
    close(
        &mut bad,
        volcano::ash_radius_km(0.1, 0.001),
        48.445567686606154,
        "ash_radius_km[0.1,0.001]",
    );
    close(
        &mut bad,
        volcano::pyroclastic_radius_km(0.1),
        3.7132710668902233,
        "pyroclastic_radius_km[0.1]",
    );
    close(
        &mut bad,
        volcano::ash_thickness_m(0.1, 10.0),
        0.06289226826587155,
        "ash_thickness_m[0.1,10]",
    );
    close(
        &mut bad,
        volcano::ash_thickness_m(0.1, 300.0),
        1.7042776334535612e-15,
        "ash_thickness_m[0.1,300]",
    );
    close(
        &mut bad,
        volcano::eruption_so2_mt(10.0),
        17.0,
        "eruption_so2_mt[10]",
    );
    close(
        &mut bad,
        volcano::ash_scale_km(10.0),
        43.08869380063768,
        "ash_scale_km[10]",
    );
    close(
        &mut bad,
        volcano::ash_radius_km(10.0, 0.001),
        291.0079953601387,
        "ash_radius_km[10,0.001]",
    );
    close(
        &mut bad,
        volcano::pyroclastic_radius_km(10.0),
        17.23547752025507,
        "pyroclastic_radius_km[10]",
    );
    close(
        &mut bad,
        volcano::ash_thickness_m(10.0, 10.0),
        0.6796771235488012,
        "ash_thickness_m[10,10]",
    );
    close(
        &mut bad,
        volcano::ash_thickness_m(10.0, 300.0),
        0.0008116501011189428,
        "ash_thickness_m[10,300]",
    );
    close(
        &mut bad,
        volcano::eruption_so2_mt(1000.0),
        269.43184271838925,
        "eruption_so2_mt[1000]",
    );
    close(
        &mut bad,
        volcano::ash_scale_km(1000.0),
        199.99999999999997,
        "ash_scale_km[1000]",
    );
    close(
        &mut bad,
        volcano::ash_radius_km(1000.0, 0.001),
        1657.7508074881985,
        "ash_radius_km[1000,0.001]",
    );
    close(
        &mut bad,
        volcano::pyroclastic_radius_km(1000.0),
        79.99999999999999,
        "pyroclastic_radius_km[1000]",
    );
    close(
        &mut bad,
        volcano::ash_thickness_m(1000.0, 10.0),
        3.784821623093689,
        "ash_thickness_m[1000,10]",
    );
    close(
        &mut bad,
        volcano::ash_thickness_m(1000.0, 300.0),
        0.8878066985127213,
        "ash_thickness_m[1000,300]",
    );
    close(
        &mut bad,
        impact::impact_rate_above(0.05),
        0.0008776927810913241,
        "impact_rate_above[0.05]",
    );
    close(
        &mut bad,
        impact::impact_rate_above(1.0),
        0.0000014,
        "impact_rate_above[1]",
    );
    close(
        &mut bad,
        impact::impact_rate_above(10.0),
        9.911240981377932e-9,
        "impact_rate_above[10]",
    );
    close(
        &mut bad,
        impact::impact_energy_j(100.0, 20000.0, 3000.0),
        314159265358979260.0,
        "impact_energy_j[100,20000,3000]",
    );
    close(
        &mut bad,
        impact::transient_crater_m(1000.0, 20000.0, 3000.0, 2700.0, 9.80665, 45.0),
        11072.143354954622,
        "transient_crater_m[1000,20000,3000]",
    );
    close(
        &mut bad,
        impact::final_crater_km(1000.0, super::G0),
        1.25,
        "final_crater_km[1000]",
    );
    close(
        &mut bad,
        impact::final_crater_km(5000.0, super::G0),
        6.1994401189944615,
        "final_crater_km[5000]",
    );
    close(
        &mut bad,
        impact::final_crater_km(50000.0, super::G0),
        83.62814613373111,
        "final_crater_km[50000]",
    );
    if !impact::is_airburst(30.0, 3000.0, super::EARTH_PRESSURE_BAR) {
        bad.push(format!("{}: bool mismatch", "is_airburst[30,3000]"));
    }
    if !impact::is_airburst(100.0, 3000.0, super::EARTH_PRESSURE_BAR) {
        bad.push(format!("{}: bool mismatch", "is_airburst[100,3000]"));
    }
    if impact::is_airburst(100.0, 7800.0, super::EARTH_PRESSURE_BAR) {
        bad.push(format!("{}: bool mismatch", "is_airburst[100,7800]"));
    }
    close(
        &mut bad,
        impact::airburst_height_km(50.0),
        10.0,
        "airburst_height_km[50]",
    );
    close(
        &mut bad,
        blast::blast_radius_km(15.0, 5.0, super::EARTH_PRESSURE_BAR),
        1.553713606828196,
        "blast_radius_km[15,5]",
    );
    close(
        &mut bad,
        blast::overpressure_psi(15.0, 2.0, super::EARTH_PRESSURE_BAR),
        3.0175324650538524,
        "overpressure_psi[15,2]",
    );
    close(
        &mut bad,
        blast::blast_lethal_area_km2(15.0, super::EARTH_PRESSURE_BAR),
        11.710412757952765,
        "blast_lethal_area_km2[15]",
    );
    close(
        &mut bad,
        blast::thermal_radius_km(15.0),
        2.185394836616946,
        "thermal_radius_km[15]",
    );
    close(
        &mut bad,
        blast::city_death_share(15.0, 3, 20.0, super::EARTH_PRESSURE_BAR),
        0.02756938311597379,
        "city_death_share[15,3,20]",
    );
    close(
        &mut bad,
        blast::blast_radius_km(1000.0, 5.0, super::EARTH_PRESSURE_BAR),
        6.299999999999999,
        "blast_radius_km[1000,5]",
    );
    close(
        &mut bad,
        blast::overpressure_psi(1000.0, 2.0, super::EARTH_PRESSURE_BAR),
        49.61249999999998,
        "overpressure_psi[1000,2]",
    );
    close(
        &mut bad,
        blast::blast_lethal_area_km2(1000.0, super::EARTH_PRESSURE_BAR),
        192.5357422603779,
        "blast_lethal_area_km2[1000]",
    );
    close(
        &mut bad,
        blast::thermal_radius_km(1000.0),
        12.227354297724556,
        "thermal_radius_km[1000]",
    );
    close(
        &mut bad,
        blast::city_death_share(1000.0, 3, 20.0, super::EARTH_PRESSURE_BAR),
        0.36849235207663744,
        "city_death_share[1000,3,20]",
    );
    close(
        &mut bad,
        blast::blast_death_share(1.0),
        0.07247796636776957,
        "blast_death_share[1]",
    );
    close(
        &mut bad,
        blast::blast_death_share(5.0),
        0.5,
        "blast_death_share[5]",
    );
    close(
        &mut bad,
        blast::blast_death_share(20.0),
        0.98,
        "blast_death_share[20]",
    );
    close(
        &mut bad,
        climate::sulfate_cooling_k(10.0),
        0.3582090434485732,
        "sulfate_cooling_k[10]",
    );
    close(
        &mut bad,
        climate::soot_cooling_k(10.0),
        2.165015773515022,
        "soot_cooling_k[10]",
    );
    close(
        &mut bad,
        climate::war_soot_tg(10.0),
        15.606849733487351,
        "war_soot_tg[10]",
    );
    close(
        &mut bad,
        climate::impact_dust_soot_eq_tg(100000.0),
        3.0,
        "impact_dust_soot_eq_tg[100000]",
    );
    close(
        &mut bad,
        climate::sulfate_cooling_k(100.0),
        1.3638470868798223,
        "sulfate_cooling_k[100]",
    );
    close(
        &mut bad,
        climate::soot_cooling_k(100.0),
        6.199115659659676,
        "soot_cooling_k[100]",
    );
    close(
        &mut bad,
        climate::war_soot_tg(100.0),
        62.13198788652252,
        "war_soot_tg[100]",
    );
    close(
        &mut bad,
        climate::impact_dust_soot_eq_tg(1000000.0),
        30.0,
        "impact_dust_soot_eq_tg[1000000]",
    );
    close(
        &mut bad,
        climate::co2_forcing_w_m2(560.0, 280.0),
        3.708337415995707,
        "co2_forcing_w_m2[560,280]",
    );
    close(
        &mut bad,
        climate::carbon_pulse_ppm(1000.0, climate::EARTH_GTC_PER_PPM),
        211.26760563380282,
        "carbon_pulse_ppm[1000]",
    );
    close(
        &mut bad,
        climate::carbon_pulse_warming_k(
            1000.0,
            climate::EARTH_CO2_BASE_PPM,
            climate::EARTH_GTC_PER_PPM,
        ),
        2.4062134226368617,
        "carbon_pulse_warming_k[1000]",
    );
    close(
        &mut bad,
        climate::absorbed_flux(1361.0, 0.3),
        238.17499999999998,
        "absorbed_flux_w_m2[1361,0.3]",
    );
    close(
        &mut bad,
        climate::runaway_margin(1361.0, 0.3, 0.0),
        43.82500000000002,
        "runaway_margin_w_m2[1361,0.3,0]",
    );
    close(
        &mut bad,
        climate::runaway_margin(2000.0, 0.3, 5.0),
        -73.0,
        "runaway_margin_w_m2[2000,0.3,5]",
    );
    close(
        &mut bad,
        climate::crop_loss_from_cooling(1.0),
        0.18941575402981292,
        "crop_loss_from_cooling[1]",
    );
    close(
        &mut bad,
        climate::crop_loss_from_cooling(4.0),
        0.670441038924811,
        "crop_loss_from_cooling[4]",
    );
    close(
        &mut bad,
        climate::crop_loss_from_cooling(10.0),
        0.9455242701308101,
        "crop_loss_from_cooling[10]",
    );
    close(
        &mut bad,
        climate::famine_death_share(0.1, 0.26),
        0.00030000000000000003,
        "famine_death_share[0.1,0.26]",
    );
    close(
        &mut bad,
        climate::famine_death_share(0.5, 0.26),
        0.18962081224574806,
        "famine_death_share[0.5,0.26]",
    );
    close(
        &mut bad,
        climate::famine_death_share(0.9, 0.26),
        0.8219000000000001,
        "famine_death_share[0.9,0.26]",
    );
    close(
        &mut bad,
        climate::stellar_warming_k(1500.0, 0.3),
        6.275365468477313,
        "stellar_warming_k[1500,0.3]",
    );
    assert!(
        bad.is_empty(),
        "{} mismatches:\n{}",
        bad.len(),
        bad.join("\n")
    );
}

/// Local daily-hazard physics (s10 3.5-3.8) against sim/hazards/{ground,sky}.py.
#[test]
fn local_physics_matches_python_reference() {
    let mut bad: Vec<String> = Vec::new();
    close(
        &mut bad,
        quake::collapse_share(5.0),
        0.0,
        "collapse_share[5]",
    );
    close(
        &mut bad,
        quake::collapse_share(6.0),
        0.00031622776601683794,
        "collapse_share[6]",
    );
    close(
        &mut bad,
        quake::collapse_share(8.0),
        0.01,
        "collapse_share[8]",
    );
    close(
        &mut bad,
        quake::collapse_share(10.0),
        0.3162277660168379,
        "collapse_share[10]",
    );
    close(
        &mut bad,
        quake::aftershock_n(7.0, 3.0, 0.0, 1.0),
        320.4687972857864,
        "aftershock_n[7,3,0,1]",
    );
    close(
        &mut bad,
        quake::aftershock_n(6.0, 4.0, 1.0, 30.0),
        4.139169146900797,
        "aftershock_n[6,4,1,30]",
    );
    close(
        &mut bad,
        volcano::ash_collapse_share(0.05, 9.80665, false, RoofClass::Timber),
        0.000011313175536098452,
        "ash_collapse_share[0.05,9.80665,false,'timber']",
    );
    close(
        &mut bad,
        volcano::ash_collapse_share(0.05, 9.80665, false, RoofClass::Sap),
        0.00014332835527913756,
        "ash_collapse_share[0.05,9.80665,false,'sap']",
    );
    close(
        &mut bad,
        volcano::ash_collapse_share(0.05, 9.80665, false, RoofClass::RcOld),
        0.0000017530176481539428,
        "ash_collapse_share[0.05,9.80665,false,'rc_old']",
    );
    close(
        &mut bad,
        volcano::ash_collapse_share(0.05, 9.80665, true, RoofClass::Timber),
        0.00002598616188975722,
        "ash_collapse_share[0.05,9.80665,true,'timber']",
    );
    close(
        &mut bad,
        volcano::ash_collapse_share(0.05, 9.80665, true, RoofClass::Sap),
        0.0005120220179890556,
        "ash_collapse_share[0.05,9.80665,true,'sap']",
    );
    close(
        &mut bad,
        volcano::ash_collapse_share(0.05, 9.80665, true, RoofClass::RcOld),
        0.0000027030489346824282,
        "ash_collapse_share[0.05,9.80665,true,'rc_old']",
    );
    close(
        &mut bad,
        volcano::ash_collapse_share(0.2, 9.80665, false, RoofClass::Timber),
        0.0256451913330365,
        "ash_collapse_share[0.2,9.80665,false,'timber']",
    );
    close(
        &mut bad,
        volcano::ash_collapse_share(0.2, 9.80665, false, RoofClass::Sap),
        0.6885427652397182,
        "ash_collapse_share[0.2,9.80665,false,'sap']",
    );
    close(
        &mut bad,
        volcano::ash_collapse_share(0.2, 9.80665, false, RoofClass::RcOld),
        0.00018912653819075365,
        "ash_collapse_share[0.2,9.80665,false,'rc_old']",
    );
    close(
        &mut bad,
        volcano::ash_collapse_share(0.2, 9.80665, true, RoofClass::Timber),
        0.11775137502941385,
        "ash_collapse_share[0.2,9.80665,true,'timber']",
    );
    close(
        &mut bad,
        volcano::ash_collapse_share(0.2, 9.80665, true, RoofClass::Sap),
        0.968885110900613,
        "ash_collapse_share[0.2,9.80665,true,'sap']",
    );
    close(
        &mut bad,
        volcano::ash_collapse_share(0.2, 9.80665, true, RoofClass::RcOld),
        0.0007027678631333911,
        "ash_collapse_share[0.2,9.80665,true,'rc_old']",
    );
    close(
        &mut bad,
        volcano::ash_collapse_share(0.5, 9.80665, false, RoofClass::Timber),
        0.9956979234042583,
        "ash_collapse_share[0.5,9.80665,false,'timber']",
    );
    close(
        &mut bad,
        volcano::ash_collapse_share(0.5, 9.80665, false, RoofClass::Sap),
        1.0,
        "ash_collapse_share[0.5,9.80665,false,'sap']",
    );
    close(
        &mut bad,
        volcano::ash_collapse_share(0.5, 9.80665, false, RoofClass::RcOld),
        0.08271727047302685,
        "ash_collapse_share[0.5,9.80665,false,'rc_old']",
    );
    close(
        &mut bad,
        volcano::ash_collapse_share(0.5, 9.80665, true, RoofClass::Timber),
        0.9999971094785813,
        "ash_collapse_share[0.5,9.80665,true,'timber']",
    );
    close(
        &mut bad,
        volcano::ash_collapse_share(0.5, 9.80665, true, RoofClass::Sap),
        1.0,
        "ash_collapse_share[0.5,9.80665,true,'sap']",
    );
    close(
        &mut bad,
        volcano::ash_collapse_share(0.5, 9.80665, true, RoofClass::RcOld),
        0.3142711453016992,
        "ash_collapse_share[0.5,9.80665,true,'rc_old']",
    );
    close(
        &mut bad,
        ground::rain_exceedance(&[
            0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
            0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
        ]),
        0.0,
        "rain_exceedance[[0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0]]",
    );
    close(
        &mut bad,
        ground::rain_exceedance(&[
            5.0, 5.0, 5.0, 5.0, 5.0, 5.0, 5.0, 5.0, 5.0, 5.0, 5.0, 5.0, 5.0, 5.0, 5.0, 5.0, 5.0,
            5.0, 5.0, 5.0, 5.0, 5.0, 5.0, 5.0,
        ]),
        1.165209951198557,
        "rain_exceedance[[5,5,5,5,5,5,5,5,5,5,5,5,5,5,5,5,5,5,5,5,5,5,5,5]]",
    );
    close(
        &mut bad,
        ground::rain_exceedance(&[
            0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
            0.0, 0.0, 0.0, 30.0, 40.0, 10.0, 0.0,
        ]),
        1.8095455539309726,
        "rain_exceedance[[0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,30,40,10,0]]",
    );
    close(
        &mut bad,
        ground::landslide_p(0.0, 5.0),
        0.0,
        "landslide_p[0,5]",
    );
    close(
        &mut bad,
        ground::landslide_p(0.0, 25.0),
        0.0,
        "landslide_p[0,25]",
    );
    close(
        &mut bad,
        ground::landslide_p(0.0, 40.0),
        0.0,
        "landslide_p[0,40]",
    );
    close(
        &mut bad,
        ground::landslide_p(0.5, 5.0),
        0.0,
        "landslide_p[0.5,5]",
    );
    close(
        &mut bad,
        ground::landslide_p(0.5, 25.0),
        0.0,
        "landslide_p[0.5,25]",
    );
    close(
        &mut bad,
        ground::landslide_p(0.5, 40.0),
        0.0,
        "landslide_p[0.5,40]",
    );
    close(
        &mut bad,
        ground::landslide_p(2.0, 5.0),
        0.0,
        "landslide_p[2,5]",
    );
    close(
        &mut bad,
        ground::landslide_p(2.0, 25.0),
        0.4209647017120421,
        "landslide_p[2,25]",
    );
    close(
        &mut bad,
        ground::landslide_p(2.0, 40.0),
        0.6321205588285577,
        "landslide_p[2,40]",
    );
    close(
        &mut bad,
        ground::avalanche_p(10.0, 5.0, 0.0, 35.0),
        0.0,
        "avalanche_p[10,5,0,35]",
    );
    close(
        &mut bad,
        ground::avalanche_p(60.0, 40.0, 5.0, 38.0),
        0.6753475326416503,
        "avalanche_p[60,40,5,38]",
    );
    close(
        &mut bad,
        ground::avalanche_p(100.0, 80.0, 20.0, 20.0),
        0.0,
        "avalanche_p[100,80,20,20]",
    );
    close(
        &mut bad,
        sky::flashes_per_km2(0.0, None),
        0.0,
        "flashes_per_km2[0]",
    );
    close(
        &mut bad,
        sky::flashes_per_km2(2.0, None),
        0.108,
        "flashes_per_km2[2]",
    );
    close(
        &mut bad,
        sky::strike_area_km2(0.1),
        0.00014811938733287958,
        "strike_area_km2[0.1]",
    );
    close(
        &mut bad,
        sky::strike_area_km2(10.0),
        0.005393217087047903,
        "strike_area_km2[10]",
    );
    close(
        &mut bad,
        sky::strike_area_km2(50.0),
        0.03720590792849721,
        "strike_area_km2[50]",
    );
    if sky::wind_damage(20.0) != 0 {
        bad.push("wind_damage 20".into());
    }
    close(
        &mut bad,
        sky::tree_down_share(20.0, sky::TreeProfile::Legacy),
        0.0,
        "tree_down_share[20]",
    );
    if sky::wind_damage(30.0) != 1 {
        bad.push("wind_damage 30".into());
    }
    close(
        &mut bad,
        sky::tree_down_share(30.0, sky::TreeProfile::Legacy),
        0.0,
        "tree_down_share[30]",
    );
    if sky::wind_damage(40.0) != 1 {
        bad.push("wind_damage 40".into());
    }
    close(
        &mut bad,
        sky::tree_down_share(40.0, sky::TreeProfile::Legacy),
        0.42992921339378043,
        "tree_down_share[40]",
    );
    if sky::wind_damage(60.0) != 3 {
        bad.push("wind_damage 60".into());
    }
    close(
        &mut bad,
        sky::tree_down_share(60.0, sky::TreeProfile::Legacy),
        1.0,
        "tree_down_share[60]",
    );
    if sky::wind_damage(70.0) != 4 {
        bad.push("wind_damage 70".into());
    }
    close(
        &mut bad,
        sky::tree_down_share(70.0, sky::TreeProfile::Legacy),
        1.0,
        "tree_down_share[70]",
    );
    close(
        &mut bad,
        sky::river_speed_ms(0.0, 100.0, &ChannelLaw::earth()),
        0.0,
        "river_speed_ms[0,100]",
    );
    close(
        &mut bad,
        sky::river_speed_ms(50.0, 100.0, &ChannelLaw::earth()),
        0.7961414021257136,
        "river_speed_ms[50,100]",
    );
    close(
        &mut bad,
        sky::river_speed_ms(300.0, 100.0, &ChannelLaw::earth()),
        1.4640693014649286,
        "river_speed_ms[300,100]",
    );
    {
        let (s, r) = sky::flood_stage(10.0, 800.0, 365.25, &ChannelLaw::earth());
        close(&mut bad, s, 0.3232583337666178, "flood_stage.0 10");
        close(&mut bad, r, 4.707921934346, "flood_stage.1 10");
    }
    {
        let (s, r) = sky::flood_stage(100.0, 800.0, 365.25, &ChannelLaw::earth());
        close(&mut bad, s, 3.2325833376661777, "flood_stage.0 100");
        close(&mut bad, r, 4.707921934346, "flood_stage.1 100");
    }
    {
        let (s, r) = sky::flood_stage(300.0, 800.0, 365.25, &ChannelLaw::earth());
        close(&mut bad, s, 9.697750012998533, "flood_stage.0 300");
        close(&mut bad, r, 4.707921934346, "flood_stage.1 300");
    }
    close(
        &mut bad,
        sky::overbank_depth_m(Some(100.0), 1.0, 1.2, &ChannelLaw::earth()),
        0.0,
        "overbank_depth_m[100,1,1.2]",
    );
    close(
        &mut bad,
        sky::overbank_depth_m(Some(100.0), 3.0, 1.2, &ChannelLaw::earth()),
        0.8726618352767823,
        "overbank_depth_m[100,3,1.2]",
    );
    close(
        &mut bad,
        sky::overbank_depth_m(None, 3.0, 1.2, &ChannelLaw::earth()),
        0.0,
        "overbank_depth_m[null,3,1.2]",
    );
    close(
        &mut bad,
        sky::overbank_depth_m(Some(5.0), 8.0, 1.5, &ChannelLaw::earth()),
        0.6767888866553644,
        "overbank_depth_m[5,8,1.5]",
    );
    if !sky::flood_fast(0.6, 2.5) {
        bad.push("flood_fast 0.6,2.5".into());
    }
    if sky::flood_fast(0.6, 1.0) {
        bad.push("flood_fast 0.6,1".into());
    }
    if sky::flood_fast(0.1, 3.0) {
        bad.push("flood_fast 0.1,3".into());
    }
    close(
        &mut bad,
        sky::drown_share(0.3, false),
        0.0006837017003155088,
        "drown_share[0.3,false]",
    );
    close(
        &mut bad,
        sky::drown_share(0.3, true),
        0.0,
        "drown_share[0.3,true]",
    );
    close(
        &mut bad,
        sky::drown_share(1.0, false),
        0.002858060112317873,
        "drown_share[1,false]",
    );
    close(
        &mut bad,
        sky::drown_share(1.0, true),
        9.226343578028207e-8,
        "drown_share[1,true]",
    );
    close(
        &mut bad,
        sky::drown_share(3.0, false),
        0.009035966858508382,
        "drown_share[3,false]",
    );
    close(
        &mut bad,
        sky::drown_share(3.0, true),
        0.09840899683634935,
        "drown_share[3,true]",
    );
    close(
        &mut bad,
        sky::crop_loss(10.0, 100.0, f64::INFINITY),
        0.9450000000000001,
        "crop_loss[10,100]",
    );
    close(
        &mut bad,
        sky::crop_loss(60.0, 100.0, f64::INFINITY),
        0.42000000000000004,
        "crop_loss[60,100]",
    );
    close(
        &mut bad,
        sky::crop_loss(150.0, 100.0, f64::INFINITY),
        0.0,
        "crop_loss[150,100]",
    );
    close(
        &mut bad,
        sky::fire_danger(Some(Fuel::Grass), 4.0, 5.0),
        0.32666305827909026,
        "fire_danger['grass',4,5]",
    );
    close(
        &mut bad,
        sky::lightning_ignition_p(Some(Fuel::Grass), 4.0, 20.0),
        0.2,
        "lightning_ignition_p['grass',4,20]",
    );
    close(
        &mut bad,
        sky::fire_danger(Some(Fuel::Grass), 10.0, 5.0),
        0.20100315602173052,
        "fire_danger['grass',10,5]",
    );
    close(
        &mut bad,
        sky::lightning_ignition_p(Some(Fuel::Grass), 10.0, 20.0),
        0.2,
        "lightning_ignition_p['grass',10,20]",
    );
    close(
        &mut bad,
        sky::fire_danger(Some(Fuel::Grass), 25.0, 5.0),
        0.0,
        "fire_danger['grass',25,5]",
    );
    close(
        &mut bad,
        sky::lightning_ignition_p(Some(Fuel::Grass), 25.0, 20.0),
        0.0,
        "lightning_ignition_p['grass',25,20]",
    );
    close(
        &mut bad,
        sky::length_breadth(8.0, Fuel::Grass),
        4.66200015184244,
        "length_breadth[8,'grass']",
    );
    close(
        &mut bad,
        sky::fire_burn_kg_s(0.5, 100.0, Fuel::Grass.load_kg_m2()),
        8.2954,
        "fire_burn_kg_s['grass',0.5,100]",
    );
    close(
        &mut bad,
        sky::fire_danger(Some(Fuel::Brush), 4.0, 5.0),
        0.10869744754518147,
        "fire_danger['brush',4,5]",
    );
    close(
        &mut bad,
        sky::lightning_ignition_p(Some(Fuel::Brush), 4.0, 20.0),
        0.2,
        "lightning_ignition_p['brush',4,20]",
    );
    close(
        &mut bad,
        sky::fire_danger(Some(Fuel::Brush), 10.0, 5.0),
        0.08958490108966481,
        "fire_danger['brush',10,5]",
    );
    close(
        &mut bad,
        sky::lightning_ignition_p(Some(Fuel::Brush), 10.0, 20.0),
        0.2,
        "lightning_ignition_p['brush',10,20]",
    );
    close(
        &mut bad,
        sky::fire_danger(Some(Fuel::Brush), 25.0, 5.0),
        0.0,
        "fire_danger['brush',25,5]",
    );
    close(
        &mut bad,
        sky::lightning_ignition_p(Some(Fuel::Brush), 25.0, 20.0),
        0.0,
        "lightning_ignition_p['brush',25,20]",
    );
    close(
        &mut bad,
        sky::length_breadth(8.0, Fuel::Brush),
        6.186804502520431,
        "length_breadth[8,'brush']",
    );
    close(
        &mut bad,
        sky::fire_burn_kg_s(0.5, 100.0, Fuel::Brush.load_kg_m2()),
        39.23500000000001,
        "fire_burn_kg_s['brush',0.5,100]",
    );
    close(
        &mut bad,
        sky::fire_danger(Some(Fuel::Litter), 4.0, 5.0),
        0.005952029858131558,
        "fire_danger['litter',4,5]",
    );
    close(
        &mut bad,
        sky::lightning_ignition_p(Some(Fuel::Litter), 4.0, 20.0),
        0.2,
        "lightning_ignition_p['litter',4,20]",
    );
    close(
        &mut bad,
        sky::fire_danger(Some(Fuel::Litter), 10.0, 5.0),
        0.004635183264118063,
        "fire_danger['litter',10,5]",
    );
    close(
        &mut bad,
        sky::lightning_ignition_p(Some(Fuel::Litter), 10.0, 20.0),
        0.2,
        "lightning_ignition_p['litter',10,20]",
    );
    close(
        &mut bad,
        sky::fire_danger(Some(Fuel::Litter), 25.0, 5.0),
        0.002852132927840389,
        "fire_danger['litter',25,5]",
    );
    close(
        &mut bad,
        sky::lightning_ignition_p(Some(Fuel::Litter), 25.0, 20.0),
        0.2,
        "lightning_ignition_p['litter',25,20]",
    );
    close(
        &mut bad,
        sky::length_breadth(8.0, Fuel::Litter),
        3.2011360344718565,
        "length_breadth[8,'litter']",
    );
    close(
        &mut bad,
        sky::fire_burn_kg_s(0.5, 100.0, Fuel::Litter.load_kg_m2()),
        56.05,
        "fire_burn_kg_s['litter',0.5,100]",
    );
    close(
        &mut bad,
        sky::fire_danger(Some(Fuel::Timber), 4.0, 5.0),
        0.03978864639034518,
        "fire_danger['timber',4,5]",
    );
    close(
        &mut bad,
        sky::lightning_ignition_p(Some(Fuel::Timber), 4.0, 20.0),
        0.2,
        "lightning_ignition_p['timber',4,20]",
    );
    close(
        &mut bad,
        sky::fire_danger(Some(Fuel::Timber), 10.0, 5.0),
        0.031531738320248436,
        "fire_danger['timber',10,5]",
    );
    close(
        &mut bad,
        sky::lightning_ignition_p(Some(Fuel::Timber), 10.0, 20.0),
        0.2,
        "lightning_ignition_p['timber',10,20]",
    );
    close(
        &mut bad,
        sky::fire_danger(Some(Fuel::Timber), 25.0, 5.0),
        0.0,
        "fire_danger['timber',25,5]",
    );
    close(
        &mut bad,
        sky::lightning_ignition_p(Some(Fuel::Timber), 25.0, 20.0),
        0.0,
        "lightning_ignition_p['timber',25,20]",
    );
    close(
        &mut bad,
        sky::length_breadth(8.0, Fuel::Timber),
        4.66200015184244,
        "length_breadth[8,'timber']",
    );
    close(
        &mut bad,
        sky::fire_burn_kg_s(0.5, 100.0, Fuel::Timber.load_kg_m2()),
        134.52,
        "fire_burn_kg_s['timber',0.5,100]",
    );
    assert!(
        bad.is_empty(),
        "{} mismatches:\n{}",
        bad.len(),
        bad.join("\n")
    );
}
