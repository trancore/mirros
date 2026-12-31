use std::{
    net::{Ipv4Addr, TcpListener},
    time::Duration,
};

use mirrors_lan::{Network, start_https};
use reqwest::{Certificate, Client, StatusCode, header};
use serde_json::{Value, json};

const JPEG_STREAM: &str = "application/vnd.mirrors.frames";

async fn post(client: &Client, origin: &str, path: &str, token: &str) -> reqwest::Response {
    client
        .post(format!("{origin}{path}"))
        .header(header::ORIGIN, origin)
        .json(&json!({ "token": token }))
        .send()
        .await
        .unwrap()
}

#[tokio::test]
async fn approved_browser_gets_frames_until_sharing_stops_or_it_is_revoked() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("devices.json");
    let address = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .local_addr()
        .unwrap();
    let origin = format!("https://{address}");
    let certificate = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
    let trusted = Certificate::from_der(certificate.cert.der()).unwrap();
    let client = Client::builder()
        .tls_certs_only([trusted])
        .no_proxy()
        .timeout(Duration::from_secs(3))
        .build()
        .unwrap();
    let network = Network { address, prefix: 8 };
    let (lan, server) = start_https(
        network.clone(),
        &file,
        root.path().into(),
        certificate.cert.der().to_vec(),
        certificate.signing_key.serialize_der(),
    )
    .await
    .unwrap();
    let frame = format!("{origin}/api/frame");
    let generation = lan.begin();
    lan.publish(generation, vec![1, 2, 3]);

    assert_eq!(
        client.get(&frame).send().await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        client
            .get(&frame)
            .header(header::ACCEPT, JPEG_STREAM)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED,
    );
    let invite = lan.invite().unwrap();
    let token = invite.split_once("#pair=").unwrap().1;
    let blocked = client
        .post(format!("{origin}/api/pair/claim"))
        .header(header::ORIGIN, "https://other.invalid")
        .json(&json!({ "token": token }))
        .send()
        .await
        .unwrap();
    assert_eq!(blocked.status(), StatusCode::FORBIDDEN);
    let claim: Value = post(&client, &origin, "/api/pair/claim", token)
        .await
        .json()
        .await
        .unwrap();
    let ticket = claim["ticket"].as_str().unwrap();
    assert_eq!(
        post(&client, &origin, "/api/pair/claim", token)
            .await
            .status(),
        StatusCode::GONE
    );
    assert_eq!(
        post(&client, &origin, "/api/pair/finish", ticket)
            .await
            .status(),
        StatusCode::ACCEPTED
    );
    assert!(lan.decide(claim["code"].as_str().unwrap(), true));
    let result = post(&client, &origin, "/api/pair/finish", ticket).await;
    assert_eq!(result.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        post(&client, &origin, "/api/pair/finish", ticket)
            .await
            .status(),
        StatusCode::GONE
    );
    let cookie = result.headers()[header::SET_COOKIE].to_str().unwrap();
    for attribute in ["HttpOnly", "Secure", "SameSite=Strict"] {
        assert!(cookie.contains(attribute));
    }
    let cookie = cookie.split(';').next().unwrap();
    let response = client
        .get(&frame)
        .header(header::COOKIE, cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.bytes().await.unwrap().as_ref(), &[1, 2, 3]);
    lan.stop();
    lan.publish(generation, vec![4, 5, 6]);
    assert_eq!(
        client
            .get(&frame)
            .header(header::COOKIE, cookie)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );

    server.shutdown();
    let address = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .local_addr()
        .unwrap();
    let (reloaded, restarted) = start_https(
        Network { address, prefix: 8 },
        &file,
        root.path().into(),
        certificate.cert.der().to_vec(),
        certificate.signing_key.serialize_der(),
    )
    .await
    .unwrap();
    let frame = format!("https://{address}/api/frame");
    let generation = reloaded.begin();
    reloaded.publish(generation, vec![7, 8, 9]);
    let response = client
        .get(&frame)
        .header(header::COOKIE, cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.bytes().await.unwrap().as_ref(), &[7, 8, 9]);

    let mut stream = client
        .get(&frame)
        .header(header::COOKIE, cookie)
        .header(header::ACCEPT, JPEG_STREAM)
        .send()
        .await
        .unwrap();
    assert_eq!(stream.headers()[header::CONTENT_TYPE], JPEG_STREAM);
    let mut packet = Vec::new();
    while packet.len() < 7 {
        packet.extend_from_slice(&stream.chunk().await.unwrap().unwrap());
    }
    assert_eq!(packet, [0, 0, 0, 3, 7, 8, 9]);
    reloaded.publish(generation, vec![10, 11]);
    packet.clear();
    while packet.len() < 6 {
        packet.extend_from_slice(&stream.chunk().await.unwrap().unwrap());
    }
    assert_eq!(packet, [0, 0, 0, 2, 10, 11]);
    reloaded.revoke(&reloaded.devices()[0]).unwrap();
    assert!(stream.chunk().await.unwrap().is_none());
    assert_eq!(
        client
            .get(&frame)
            .header(header::COOKIE, cookie)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED,
    );
    assert!(
        mirrors_lan::Lan::new(network, &file)
            .unwrap()
            .devices()
            .is_empty()
    );
    restarted.shutdown();
}
