use super::*;
use serde_json::json;

#[test]
fn sequence_clock_holds_integral_pictures_and_keeps_fractional_rate_pts() -> Result<()> {
    let root = tempfile::tempdir()?;
    image::RgbaImage::new(2, 1).save(root.path().join("frame.png"))?;
    let doc = json!({
        "size":[640,480], "rate":"30000/1001",
        "media":{"s":{"type":"image_sequence","rate":"30000/1001","frame_origin":71,
            "files":["frame.png","frame.png","frame.png"]}}
    });
    let clip = json!({"at":9,"src":"s","in":2,"speed":"-1/2","duration":5});
    let source = Source::media(&doc, root.path(), &clip)?;
    assert_eq!(source.size, [2, 1]);
    assert_eq!(source.frame_origin, 71);
    assert_eq!(source.speed_sign, -1);
    let pairs = (9..14)
        .map(|frame| source.picture(frame))
        .collect::<Result<Vec<_>>>()?;
    assert_eq!(
        pairs,
        [
            (2, 66_733_333),
            (1, 33_366_666),
            (1, 33_366_666),
            (0, 0),
            (0, 0)
        ]
    );
    let clip = json!({"at":3,"src":"s","duration":4,"ramp":{"offset":1,
        "keys":[{"at":0,"speed":"1/2"},{"at":5,"speed":"1/2"}]}});
    let source = Source::media(&doc, root.path(), &clip)?;
    assert_eq!(source.picture(3)?.0, 0);
    assert_eq!(source.picture(4)?.0, 1);
    assert_eq!(source.picture(5)?.0, 1);
    assert_eq!(source.picture(6)?.0, 2);
    Ok(())
}

#[test]
fn pin_samples_fractional_motion_then_holds_only_while_inside_the_track() -> Result<()> {
    let root = tempfile::tempdir()?;
    let track = json!({
        "version":1, "from":0, "to":3, "model":"translation", "width":64, "height":64,
        "roi":{"x":8,"y":8,"w":16,"h":16},
        "frames":[
            {"frame":0,"status":"tracked","motion":[[1,0,0],[0,1,0],[0,0,1]],
                "confidence":1,"matches":8,"inliers":8,"rms_px":0,"center":{"x":16,"y":16}},
            {"frame":1,"status":"tracked","motion":[[1,0,8],[0,1,2],[0,0,1]],
                "confidence":0.5,"matches":8,"inliers":4,"rms_px":0,"center":{"x":24,"y":18}},
            {"frame":2,"status":"lost","reason":"too_few_points","matches":0,"inliers":0,"confidence":0}
        ]
    });
    fs::write(root.path().join("track.json"), serde_json::to_vec(&track)?)?;
    let doc = json!({"version":1,"size":[64,64],"rate":"24","media":{"card":{"type":"solid"}},"clips":[
        {"id":"selected","src":"card","track":7,"at":50,"in":0,"duration":7,"pin":{"path":"track.json","rate":"12"}},
        {"id":"other","src":"card","track":1,"at":50,"in":0,"duration":7,"pin":{"path":"track.json","rate":"24"}}
    ]});
    let film =
        crate::bloodshot::prepare_value(doc.clone(), &root.path().join("project.json"), false)?
            .film;
    // The query reuses the compiled data even if the track subsequently changes.
    fs::remove_file(root.path().join("track.json"))?;
    let source = Source::from_film(&doc, root.path(), &doc["clips"][0], &film)?;
    let pin = |frame| source.pin(frame, [0.5, 0.5])?.context("missing pin");
    let half = pin(51)?;
    assert_eq!(half.clock, "1/2");
    assert_eq!(half.confidence, 0.75);
    assert_eq!(half.point, Some([20., 17.]));
    let held = pin(54)?;
    assert_eq!(held.status, "held");
    assert_eq!(held.point, Some([24., 18.]));
    assert_eq!(held.confidence, 0);
    assert_eq!(pin(56)?.status, "outside_track");
    Ok(())
}
