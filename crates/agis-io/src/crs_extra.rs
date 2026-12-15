// EPSG codes the built-in set (`crs-definitions` 0.6) does not have yet: (code, name, proj4,
// WKT 1). Included by build.rs and by crs.rs. The definitions are those of PROJ 9.8.1.
//
// LKS-2020 is in force in Latvia from 1 October 2026. Its Latvia TM has the parameters of
// LKS-92 (3059); the datums differ by about 0.07–0.15 m, a shift that needs the NTv2 grid
// EPSG:10838, which A-GIS does not ship. `+towgs84=0,…` makes proj4rs apply a null shift,
// like the 3059 definition does.
const EXTRA_CRS: &[(u16, &str, &str, &str)] = &[
    (
        10305,
        "LKS-2020",
        "+proj=longlat +ellps=GRS80 +towgs84=0,0,0,0,0,0,0 +no_defs",
        r#"GEOGCS["LKS-2020",DATUM["Latvian_coordinate_system_2020",SPHEROID["GRS 1980",6378137,298.257222101,AUTHORITY["EPSG","7019"]],AUTHORITY["EPSG","1356"]],PRIMEM["Greenwich",0,AUTHORITY["EPSG","8901"]],UNIT["degree",0.0174532925199433,AUTHORITY["EPSG","9122"]],AUTHORITY["EPSG","10305"]]"#,
    ),
    (
        10306,
        "LKS-2020 / Latvia TM",
        "+proj=tmerc +lat_0=0 +lon_0=24 +k=0.9996 +x_0=500000 +y_0=-6000000 +ellps=GRS80 +towgs84=0,0,0,0,0,0,0 +units=m +no_defs",
        r#"PROJCS["LKS-2020 / Latvia TM",GEOGCS["LKS-2020",DATUM["Latvian_coordinate_system_2020",SPHEROID["GRS 1980",6378137,298.257222101,AUTHORITY["EPSG","7019"]],AUTHORITY["EPSG","1356"]],PRIMEM["Greenwich",0,AUTHORITY["EPSG","8901"]],UNIT["degree",0.0174532925199433,AUTHORITY["EPSG","9122"]],AUTHORITY["EPSG","10305"]],PROJECTION["Transverse_Mercator"],PARAMETER["latitude_of_origin",0],PARAMETER["central_meridian",24],PARAMETER["scale_factor",0.9996],PARAMETER["false_easting",500000],PARAMETER["false_northing",-6000000],UNIT["metre",1,AUTHORITY["EPSG","9001"]],AUTHORITY["EPSG","10306"]]"#,
    ),
];
