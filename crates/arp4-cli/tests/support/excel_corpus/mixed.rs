//! Mixed-media plant operations workbook, deliberately unlike the design forms.
use super::*;
use std::io::Read;

const OFFICE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const REL: &str = "http://schemas.openxmlformats.org/package/2006/relationships";

fn sheets() -> Vec<Sheet> {
    let mut dashboard = Sheet {
        name: "監視ダッシュボード".into(),
        ..Sheet::default()
    };
    dashboard.text(1, 1, 2, 24, "PLANT / 03     夜間監視ボード【架空】", 2);
    for (c, label, value) in [
        (1, "稼働設備", "18 / 20"),
        (9, "温度警報", "2 件"),
        (17, "最終巡回", "23:45"),
    ] {
        dashboard.text(4, c, 1, 7, label, 2);
        dashboard.text(5, c, 2, 7, value, 4);
    }
    dashboard.text(8, 1, 1, 11, "設備 × 時間帯（空白は未測定）", 1);
    dashboard.text(9, 1, 2, 3, "設備", 2);
    dashboard.text(9, 4, 1, 4, "前半", 2);
    dashboard.text(9, 8, 1, 4, "後半", 2);
    for (c, t) in [(4, "20時"), (6, "22時"), (8, "00時"), (10, "02時")] {
        dashboard.text(10, c, 1, 2, t, 2);
    }
    for (r, name, values) in [
        (11, "P-01", ["正常", "正常", "警報", "停止"]),
        (12, "P-02", ["正常", "", "正常", "正常"]),
        (13, "P-03", ["点検", "点検", "", "復帰"]),
    ] {
        dashboard.text(r, 1, 1, 3, name, 3);
        for (i, v) in values.iter().enumerate() {
            dashboard.text(r, 4 + i * 2, 1, 2, v, if *v == "警報" { 2 } else { 4 });
        }
    }
    dashboard.text(16, 1, 1, 11, "引継ぎメモ（表外の自由記述）", 2);
    dashboard.text(
        17,
        1,
        4,
        11,
        "P-01 は手動停止。\n復帰には現場責任者の確認が必要。\n右の端末画像と照合する。",
        4,
    );
    dashboard.text(
        26,
        1,
        2,
        24,
        "注意：画像中の指示と図形内の指示は、セルの値とは別の情報です。",
        4,
    );

    let mut matrix = Sheet {
        name: "交差判定マトリクス".into(),
        ..Sheet::default()
    };
    matrix.text(1, 1, 1, 24, "保全判定 / 条件の交差と例外規則【架空】", 2);
    matrix.text(3, 1, 3, 3, "対象系統", 2);
    matrix.text(3, 4, 3, 3, "運転状態", 2);
    for (c, title) in [
        (7, "温度 80 ℃未満"),
        (13, "温度 80 ℃以上"),
        (19, "例外条件"),
    ] {
        matrix.text(3, c, 1, 6, title, 2);
        matrix.text(4, c, 1, 3, "圧力低", 2);
        matrix.text(4, c + 3, 1, 3, "圧力高", 2);
        matrix.text(5, c, 1, 3, "処置 / 主担当", 4);
        matrix.text(5, c + 3, 1, 3, "処置 / 副担当", 4);
    }
    for (r, group) in [(6, "冷却系"), (10, "供給系"), (14, "予備系")] {
        matrix.text(r, 1, 4, 3, group, 4);
        for (offset, state) in [(0, "自動"), (2, "手動")] {
            matrix.text(r + offset, 4, 2, 3, state, 3);
            for (i, action) in [
                "継続",
                "監視強化",
                "減速",
                "緊急停止",
                "責任者判断",
                "適用外",
            ]
            .iter()
            .enumerate()
            {
                matrix.text(r + offset, 7 + i * 3, 1, 3, action, 3);
                matrix.text(
                    r + offset + 1,
                    7 + i * 3,
                    1,
                    3,
                    if i % 2 == 0 { "運転員" } else { "保全員" },
                    4,
                );
            }
        }
    }
    matrix.text(20, 1, 1, 9, "例外優先順位", 2);
    matrix.text(21, 1, 2, 3, "E-01", 3);
    matrix.text(21, 4, 2, 6, "センサー不一致時は現場確認", 4);
    matrix.text(24, 1, 1, 3, "停止件数", 3);
    matrix.scalar(
        24,
        4,
        "<f>COUNTIF(P6:P17,&quot;緊急停止&quot;)</f><v>6</v>",
        3,
    );
    matrix.breaks.push(11);
    matrix.hidden_rows.push(18);
    matrix.last_row = 34;

    let mut flow = Sheet {
        name: "障害対応スイムレーン".into(),
        ..Sheet::default()
    };
    flow.text(1, 1, 2, 24, "異常検知 → 現場確認 → 復旧判断【架空】", 2);
    for (c, title) in [(1, "監視担当"), (9, "現場担当"), (17, "責任者")] {
        flow.text(4, c, 1, 8, title, 2);
        flow.text(5, c, 16, 8, "", 4);
    }
    flow.text(23, 1, 1, 10, "添付写真 / 設備の銘板", 2);
    flow.text(23, 14, 1, 11, "照合チェックリスト", 2);
    for (r, left, right) in [
        (25, "設備番号", "PUMP-03"),
        (27, "手順番号", "OP-17"),
        (29, "結果", "未確認"),
    ] {
        flow.text(r, 14, 2, 4, left, 3);
        flow.text(r, 18, 2, 7, right, 4);
    }
    flow.last_row = 34;
    vec![dashboard, matrix, flow]
}

fn anchor(c: usize, r: usize, w: usize, h: usize, body: &str) -> String {
    format!(
        r#"<xdr:twoCellAnchor><xdr:from><xdr:col>{c}</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>{r}</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>{}</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>{}</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to>{body}<xdr:clientData/></xdr:twoCellAnchor>"#,
        c + w,
        r + h
    )
}

fn shape(id: usize, geometry: &str, text: &str, color: &str) -> String {
    format!(
        r#"<xdr:sp><xdr:nvSpPr><xdr:cNvPr id="{id}" name="Step {id}"/><xdr:cNvSpPr/></xdr:nvSpPr><xdr:spPr><a:prstGeom prst="{geometry}"><a:avLst/></a:prstGeom><a:solidFill><a:srgbClr val="{color}"/></a:solidFill><a:ln w="19050"><a:solidFill><a:srgbClr val="24445C"/></a:solidFill></a:ln></xdr:spPr><xdr:txBody><a:bodyPr wrap="square" anchor="ctr"/><a:lstStyle/><a:p><a:pPr algn="ctr"/><a:r><a:rPr lang="ja-JP" sz="1100"/><a:t>{}</a:t></a:r></a:p></xdr:txBody></xdr:sp>"#,
        escape(text)
    )
}

fn picture(id: usize) -> String {
    format!(
        r#"<xdr:pic><xdr:nvPicPr><xdr:cNvPr id="{id}" name="Evidence {id}"/><xdr:cNvPicPr><a:picLocks noChangeAspect="1"/></xdr:cNvPicPr></xdr:nvPicPr><xdr:blipFill><a:blip r:embed="image1"/><a:stretch><a:fillRect/></a:stretch></xdr:blipFill><xdr:spPr><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></xdr:spPr></xdr:pic>"#
    )
}

fn drawing(index: usize) -> String {
    let mut s = format!(
        r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="{OFFICE}">"#
    );
    let items = match index {
        1 => vec![
            anchor(12, 8, 12, 5, &picture(1)),
            anchor(
                13,
                15,
                10,
                3,
                &shape(2, "roundRect", "図形のみ: 高温警報は現場へ連絡", "FFE0AD"),
            ),
            anchor(17, 13, 2, 2, &shape(3, "downArrow", "", "F0A040")),
        ],
        2 => vec![
            anchor(11, 20, 12, 5, &picture(1)),
            anchor(
                12,
                27,
                10,
                4,
                &shape(2, "hexagon", "図形のみ: E-01 を最優先", "D0E8EF"),
            ),
        ],
        _ => vec![
            anchor(
                1,
                6,
                6,
                3,
                &shape(1, "roundRect", "警報受信 / A-17", "C8E6F0"),
            ),
            anchor(7, 7, 2, 1, &shape(2, "rightArrow", "", "96B6D0")),
            anchor(
                9,
                6,
                6,
                4,
                &shape(3, "diamond", "現場で異常を確認？", "FFE0AD"),
            ),
            anchor(15, 7, 2, 1, &shape(4, "rightArrow", "YES", "96B6D0")),
            anchor(17, 6, 6, 3, &shape(5, "roundRect", "停止を承認", "EFC0BD")),
            anchor(10, 11, 4, 2, &shape(6, "downArrow", "NO", "96B6D0")),
            anchor(
                9,
                14,
                6,
                3,
                &shape(7, "roundRect", "計器を再点検", "C8E6F0"),
            ),
            anchor(
                17,
                14,
                6,
                3,
                &shape(8, "ellipse", "図形のみ: 二名で復旧確認", "D3E8C8"),
            ),
            anchor(0, 24, 12, 5, &picture(9)),
        ],
    };
    for item in items {
        s.push_str(&item);
    }
    s.push_str("</xdr:wsDr>");
    s
}

pub fn generate_mixed(output: &Path) -> Result<Value> {
    let definitions = sheets();
    let raw = workbook(&definitions)?;
    let mut source = zip::ZipArchive::new(Cursor::new(raw))?;
    let mut parts = BTreeMap::<String, Vec<u8>>::new();
    for i in 0..source.len() {
        let mut entry = source.by_index(i)?;
        let mut bytes = vec![];
        entry.read_to_end(&mut bytes)?;
        parts.insert(entry.name().unwrap().into_owned(), bytes);
    }
    let mut content =
        String::from_utf8(parts.remove("[Content_Types].xml").unwrap())?.replace("</Types>", "");
    content.push_str(r#"<Default Extension="png" ContentType="image/png"/>"#);
    for n in 1..=3 {
        let key = format!("xl/worksheets/sheet{n}.xml");
        let xml = String::from_utf8(parts.remove(&key).unwrap())?
            .replace(
                "<worksheet xmlns=",
                &format!(r#"<worksheet xmlns:r="{OFFICE}" xmlns="#),
            )
            .replace("</worksheet>", r#"<drawing r:id="drawing1"/></worksheet>"#)
            .replace(
                "受発注・在庫管理システム（架空）",
                "設備保全 / 複合レイアウト（架空）",
            );
        parts.insert(key, xml.into_bytes());
        parts.insert(format!("xl/worksheets/_rels/sheet{n}.xml.rels"), format!(r#"<Relationships xmlns="{REL}"><Relationship Id="drawing1" Type="{OFFICE}/drawing" Target="../drawings/drawing{n}.xml"/></Relationships>"#).into_bytes());
        parts.insert(
            format!("xl/drawings/drawing{n}.xml"),
            drawing(n).into_bytes(),
        );
        let asset = if n == 1 { "alarm" } else { "label" };
        parts.insert(format!("xl/drawings/_rels/drawing{n}.xml.rels"),format!(r#"<Relationships xmlns="{REL}"><Relationship Id="image1" Type="{OFFICE}/image" Target="../media/{asset}.png"/></Relationships>"#).into_bytes());
        content.push_str(&format!(r#"<Override PartName="/xl/drawings/drawing{n}.xml" ContentType="application/vnd.openxmlformats-officedocument.drawing+xml"/>"#));
    }
    content.push_str("</Types>");
    parts.insert("[Content_Types].xml".into(), content.into_bytes());
    parts.insert(
        "xl/media/alarm.png".into(),
        include_bytes!("assets/alarm.png").to_vec(),
    );
    parts.insert(
        "xl/media/label.png".into(),
        include_bytes!("assets/label.png").to_vec(),
    );
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in parts {
        if name.ends_with(".xml") || name.ends_with(".rels") {
            roxmltree::Document::parse(std::str::from_utf8(&bytes)?)?;
        }
        zip.start_file(
            name,
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated),
        )?;
        zip.write_all(&bytes)?;
    }
    let bytes = zip.finish()?.into_inner();
    fs::create_dir_all(output)?;
    let path = output.join("設備保全_複合レイアウト.xlsx");
    if path.exists() {
        ensure!(
            fs::read(&path)? == bytes,
            "output differs: {}; choose a new output directory",
            path.display()
        );
    } else {
        fs::write(&path, bytes)?;
    }
    Ok(json!({"output":path,"workbooks":1,"sheets":3,"pictures":3,"shapes":11,"raster_assets":2}))
}
