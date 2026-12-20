mod fixture {
    include!("playback_queue.rs");

    use playback_queue::{edit_queue_in, QueueEditRequest, QueuePage};

    pub(super) fn process_url(input: &str) -> Result<url::Url> {
        test_url(input)
    }

    pub(super) async fn process_migrate(pool: &PgPool) -> Result<()> {
        migrate(pool).await
    }

    async fn edit(
        pool: &PgPool,
        user: Uuid,
        id: Uuid,
        revision: i32,
        current: Uuid,
        action: serde_json::Value,
    ) -> std::result::Result<QueuePage, playback_queue::QueueError> {
        let input: QueueEditRequest = serde_json::from_value(serde_json::json!({
            "revision": revision, "currentId": current, "edit": action
        }))
        .unwrap();
        let mut tx = pool.begin().await.unwrap();
        let result = edit_queue_in(
            &mut tx,
            user,
            Path::new("/synthetic/music"),
            None,
            id,
            input,
        )
        .await;
        if result.is_ok() {
            tx.commit().await.unwrap();
        } else {
            tx.rollback().await.unwrap();
        }

        result
    }

    async fn exercise_library_filters(pool: &PgPool) -> Result<()> {
        let users: Vec<Uuid> = sqlx::query_scalar("INSERT INTO users(email,name,password_hash) VALUES ('filter-a@example.invalid','A','x'),('filter-b@example.invalid','B','x') RETURNING id").fetch_all(pool).await?;
        let tracks: Vec<Uuid> = sqlx::query_scalar(
            "INSERT INTO tracks(title,artist,album,codec,existing_codec,year,stage,existing_library_key,existing_file_path) VALUES
            ('Café','Filter %_\\ Artist','Album %_\\','FLAC','mp3',2020,'ready','mint-fs:filter-a.flac','/synthetic/music/filter-a.flac'),
            ('Café Remix','Filter %_\\ Artist','Album %_\\',NULL,'flac',2021,'ready','mint-fs:filter-b.flac','/synthetic/music/filter-b.flac'),
            ('Café','Filter XXX Artist','Album XXX','mp3',NULL,1999,'ready','mint-fs:filter-c.mp3','/synthetic/music/filter-c.mp3'),
            ('Café','Filter %_\\ Artist','Album %_\\','flac',NULL,2020,'ready','mint-fs:../unsafe.flac','/synthetic/music/../unsafe.flac') RETURNING id"
        ).fetch_all(pool).await?;
        sqlx::query("INSERT INTO track_analysis(track_id,result) VALUES
          ($1,'{\"classification\":{\"genres\":[{\"name\":\"Rock\",\"subgenre\":\"Dream Pop\"}],\"moods\":[{\"name\":\"Calm\"}],\"voiceInstrumental\":{\"label\":\"Vocal\"}},\"tempo\":{\"bpm\":120},\"key\":{\"camelot\":\"8A\",\"name\":\"A minor\"}}'),
          ($2,'{\"classification\":{\"genres\":[{\"name\":\"Rock\",\"subgenre\":\"Dream Pop\"}],\"moods\":[{\"name\":\"Calm\"}],\"voiceInstrumental\":{\"label\":\"Vocal\"}},\"tempo\":{\"bpm\":120},\"key\":{\"camelot\":\"8A\",\"name\":\"A minor\"}}'),
          ($3,'{\"classification\":{\"genres\":\"bad\",\"moods\":{}},\"tempo\":{\"bpm\":\"not-a-number\"}}')")
            .bind(tracks[0]).bind(tracks[1]).bind(tracks[2]).execute(pool).await?;
        let root = Path::new("/synthetic/music");
        let filters = [
            serde_json::json!({"artist":"%_\\"}),
            serde_json::json!({"album":"%_\\"}),
            serde_json::json!({"codec":" FLAC "}),
            serde_json::json!({"minYear":2020,"maxYear":2021}),
            serde_json::json!({"genre":" dream pop "}),
            serde_json::json!({"mood":" CALM "}),
            serde_json::json!({"minBpm":120,"maxBpm":120}),
            serde_json::json!({"camelotKey":"8a"}),
            serde_json::json!({"camelotKey":"a MINOR"}),
            serde_json::json!({"vocalType":"vocal"}),
        ];
        for filter in filters {
            let collection = serde_json::json!({"kind":"library","query":"café","filters":filter});
            let page = open_queue(
                pool,
                users[0],
                root,
                None,
                collection_input(collection, false, None, None),
            )
            .await?;
            assert_eq!(
                page.items.iter().map(|item| item.id).collect::<Vec<_>>(),
                vec![tracks[0], tracks[1]]
            );
        }
        let combined = serde_json::json!({"kind":"library","query":"CAFE","filters":{
            "artist":"%_\\","album":"%_\\","codec":"FLAC","minYear":2020,"maxYear":2021,
            "genre":"rock","mood":"calm","minBpm":119.5,"maxBpm":120.5,"camelotKey":"8a","vocalType":"vocal"
        }});
        let base = open_queue(
            pool,
            users[0],
            root,
            None,
            collection_input(combined.clone(), false, None, None),
        )
        .await?;
        assert_eq!(
            base.items.iter().map(|item| item.id).collect::<Vec<_>>(),
            vec![tracks[0], tracks[1]]
        );
        let current = base.items[0].queue_id;
        let typo = open_queue(
            pool,
            users[0],
            root,
            None,
            collection_input(
                serde_json::json!({"kind":"library","query":"caff","filters":{"artist":"%_\\"}}),
                false,
                None,
                None,
            ),
        )
        .await?;
        assert_eq!(
            typo.items.iter().map(|item| item.id).collect::<Vec<_>>(),
            vec![tracks[0], tracks[1]]
        );
        let unicode = open_queue(pool, users[0], root, None, collection_input(
            serde_json::json!({"kind":"library","query":"  CAFÉ 🎵 café  ","filters":{"artist":"%_\\","minYear":2020.0}}), false, None, None)).await?;
        assert_eq!(
            unicode.items.iter().map(|item| item.id).collect::<Vec<_>>(),
            vec![tracks[0], tracks[1]]
        );
        let action =
            serde_json::json!({"action":"append-collection","collection":combined,"next":false});
        assert_eq!(
            edit(pool, users[1], base.context.id, 1, current, action.clone())
                .await
                .unwrap_err()
                .status,
            404
        );
        assert_eq!(
            edit(pool, users[0], base.context.id, 2, current, action.clone())
                .await
                .unwrap_err()
                .status,
            409
        );
        assert_eq!(edit(pool, users[0], base.context.id, 1, current,
            serde_json::json!({"action":"append-collection","collection":{"kind":"library","filters":{"minBpm":150,"maxBpm":100}},"next":false})).await.unwrap_err().status, 400);
        let appended = edit(pool, users[0], base.context.id, 1, current, action).await?;
        assert_eq!(
            appended
                .items
                .iter()
                .map(|item| item.id)
                .collect::<Vec<_>>(),
            vec![tracks[0], tracks[1], tracks[0], tracks[1]]
        );
        for invalid in [
            serde_json::json!({"minYear":2021,"maxYear":2020}),
            serde_json::json!({"minBpm":121,"maxBpm":120}),
            serde_json::json!({"minYear":999}),
            serde_json::json!({"minBpm":"120"}),
            serde_json::json!({"vocalType":"Vocal"}),
            serde_json::json!({"unexpected":1}),
            serde_json::json!({"artist":null}),
        ] {
            let collection = serde_json::json!({"kind":"library","filters":invalid});
            assert_eq!(
                open_queue(
                    pool,
                    users[0],
                    root,
                    None,
                    collection_input(collection, false, None, None)
                )
                .await
                .unwrap_err()
                .status,
                400
            );
        }
        for q in ["!!!", "\0", "é".repeat(101).as_str()] {
            let collection = serde_json::json!({"kind":"library","query":q});
            assert_eq!(
                open_queue(
                    pool,
                    users[0],
                    root,
                    None,
                    collection_input(collection, false, None, None)
                )
                .await
                .unwrap_err()
                .status,
                400
            );
        }
        let boundary_query = format!("{}ca{}", "🎵".repeat(49), "🎵".repeat(49));
        let valid = serde_json::json!({"kind":"library","query":boundary_query,"filters":{"artist":"%_\\"}});
        let page = open_queue(
            pool,
            users[0],
            root,
            None,
            collection_input(valid, false, None, None),
        )
        .await?;
        assert_eq!(
            page.items.iter().map(|item| item.id).collect::<Vec<_>>(),
            vec![tracks[0], tracks[1]]
        );
        let too_long = serde_json::json!({"kind":"library","query":format!("{boundary_query}🎵")});
        assert_eq!(
            open_queue(
                pool,
                users[0],
                root,
                None,
                collection_input(too_long, false, None, None)
            )
            .await
            .unwrap_err()
            .status,
            400
        );
        let artist = "🎵".repeat(200);
        let boundary_track: Uuid = sqlx::query_scalar("INSERT INTO tracks(title,artist,stage,existing_library_key,existing_file_path) VALUES('Astral',$1,'ready','mint-fs:filter-astral.mp3','/synthetic/music/filter-astral.mp3') RETURNING id")
            .bind(&artist).fetch_one(pool).await?;
        let page = open_queue(
            pool,
            users[0],
            root,
            None,
            collection_input(
                serde_json::json!({"kind":"library","filters":{"artist":artist}}),
                false,
                None,
                None,
            ),
        )
        .await?;
        assert_eq!(
            page.items.iter().map(|item| item.id).collect::<Vec<_>>(),
            vec![boundary_track]
        );
        let invalid =
            serde_json::json!({"kind":"library","filters":{"artist":format!("{artist}🎵")}});
        assert_eq!(
            open_queue(
                pool,
                users[0],
                root,
                None,
                collection_input(invalid, false, None, None)
            )
            .await
            .unwrap_err()
            .status,
            400
        );
        Ok(())
    }

    async fn exercise_smart_queues(pool: &PgPool) -> Result<()> {
        let users: Vec<Uuid> = sqlx::query_scalar("INSERT INTO users(email,name,password_hash) VALUES
          ('smart-owner@example.invalid','Owner','x'),('smart-member@example.invalid','Member','x'),
          ('smart-pending@example.invalid','Pending','x'),('smart-stranger@example.invalid','Stranger','x') RETURNING id").fetch_all(pool).await?;
        let tracks: Vec<Uuid> = sqlx::query_scalar("INSERT INTO tracks(title,artist,album,codec,existing_codec,year,stage,created_at,existing_library_key,existing_file_path) VALUES
          ('A unsafe','Smart %_\\ Artist','Other','mp3',NULL,1990,'ready',now()-interval '5 days','mint-fs:../unsafe.mp3','/synthetic/music/../unsafe.mp3'),
          ('B %_\\ song','Smart %_\\ Artist','Record %_\\','FLAC','mp3',2020,'ready',now()-interval '2 days','mint-fs:smart-b.flac','/synthetic/music/smart-b.flac'),
          ('C song','Smart %_\\ Artist','Other',NULL,'mp3',2010,'analyzing',now()-interval '1 day','mint-fs:smart-c.mp3','/synthetic/music/smart-c.mp3'),
          ('D song','Smart %_\\ Artist','Other','mp3',NULL,2000,'ready',now()-interval '4 days','mint-fs:smart-d.mp3','/synthetic/music/smart-d.mp3'),
          ('E queued','Smart %_\\ Artist','Other','mp3',NULL,2000,'queued',now(),'mint-fs:smart-e.mp3','/synthetic/music/smart-e.mp3') RETURNING id").fetch_all(pool).await?;
        sqlx::query("INSERT INTO track_analysis(track_id,result) VALUES($1,'{\"classification\":{\"genres\":[{\"name\":\"Rock\",\"subgenre\":\"Dream Pop\"}],\"moods\":[{\"name\":\"chill\"}],\"voiceInstrumental\":{\"label\":\"vocal\"}},\"tempo\":{\"bpm\":120},\"key\":{\"camelot\":\"8A\",\"name\":\"A harmonic minor\"}}')")
            .bind(tracks[1]).execute(pool).await?;
        sqlx::query("INSERT INTO music_likes(user_id,track_id) VALUES($1,$2),($1,$3),($4,$5)")
            .bind(users[0])
            .bind(tracks[1])
            .bind(tracks[2])
            .bind(users[1])
            .bind(tracks[3])
            .execute(pool)
            .await?;
        sqlx::query("INSERT INTO music_history(user_id,track_id,listened_ms) VALUES($1,$2,1),($1,$2,1),($1,$3,1),($4,$5,1)")
            .bind(users[0]).bind(tracks[1]).bind(tracks[2]).bind(users[1]).bind(tracks[3]).execute(pool).await?;
        // Heard twice, lately only once; the other song was last heard long ago.
        sqlx::query("UPDATE music_history h SET created_at=now()-interval '40 days' WHERE user_id=$1 AND (track_id=$3 OR id=(SELECT id FROM music_history WHERE user_id=$1 AND track_id=$2 LIMIT 1))")
            .bind(users[0]).bind(tracks[1]).bind(tracks[2]).execute(pool).await?;
        let playlist: Uuid = sqlx::query_scalar("INSERT INTO music_collections(owner_id,title,rules) VALUES($1,'Smart',$2) RETURNING id")
            .bind(users[0]).bind(serde_json::json!({"artist":"Smart %_\\ Artist","order":"artist","limit":100})).fetch_one(pool).await?;
        sqlx::query("INSERT INTO music_members(collection_id,user_id,accepted) VALUES($1,$2,true),($1,$3,false)")
            .bind(playlist).bind(users[1]).bind(users[2]).execute(pool).await?;
        let collection = serde_json::json!({"kind":"playlist","id":playlist});
        let open = |user| {
            open_queue(
                pool,
                user,
                Path::new("/synthetic/music"),
                None,
                collection_input(collection.clone(), false, None, None),
            )
        };
        for user in [users[2], users[3]] {
            assert_eq!(open(user).await.unwrap_err().status, 404);
        }
        let page = open(users[1]).await?;
        assert_eq!(
            page.items.iter().map(|x| x.id).collect::<Vec<_>>(),
            vec![tracks[1], tracks[2], tracks[3]]
        );
        assert_eq!(
            page.items
                .iter()
                .map(|x| x.occurrence_id)
                .collect::<Vec<_>>(),
            vec![Some(tracks[1]), Some(tracks[2]), Some(tracks[3])]
        );
        let selected = open_queue(
            pool,
            users[1],
            Path::new("/synthetic/music"),
            None,
            collection_input(collection.clone(), false, Some(tracks[2]), Some(tracks[2])),
        )
        .await?;
        assert_eq!(selected.context.position, 1);
        assert_eq!(
            open_queue(
                pool,
                users[1],
                Path::new("/synthetic/music"),
                None,
                collection_input(collection.clone(), false, Some(tracks[2]), Some(tracks[1]))
            )
            .await
            .unwrap_err()
            .status,
            409
        );

        let cases = [
            (serde_json::json!({"limit":2}), vec![tracks[1]]),
            (
                serde_json::json!({"liked":true}),
                vec![tracks[1], tracks[2]],
            ),
            (serde_json::json!({"liked":false}), vec![tracks[3]]),
            (serde_json::json!({"neverPlayed":true}), vec![tracks[3]]),
            (
                serde_json::json!({"neverPlayed":false}),
                vec![tracks[1], tracks[2], tracks[3]],
            ),
            (
                serde_json::json!({"notPlayedWithinDays":30}),
                vec![tracks[2], tracks[3]],
            ),
            (
                serde_json::json!({"order":"least-played"}),
                vec![tracks[3], tracks[2], tracks[1]],
            ),
            (
                serde_json::json!({"order":"newest"}),
                vec![tracks[2], tracks[1], tracks[3]],
            ),
            (
                serde_json::json!({"addedWithinDays":3}),
                vec![tracks[1], tracks[2]],
            ),
            (serde_json::json!({"title":"%_\\"}), vec![tracks[1]]),
            (serde_json::json!({"album":"%_\\"}), vec![tracks[1]]),
            (serde_json::json!({"codec":"FLAC"}), vec![tracks[1]]),
            (
                serde_json::json!({"codec":"MP3","minYear":2000,"maxYear":2010}),
                vec![tracks[2], tracks[3]],
            ),
            (serde_json::json!({"genre":"Dream Pop"}), vec![tracks[1]]),
            (serde_json::json!({"mood":"chill"}), vec![tracks[1]]),
            (
                serde_json::json!({"minBpm":120,"maxBpm":120}),
                vec![tracks[1]],
            ),
            (
                serde_json::json!({"camelotKey":"A harmonic minor"}),
                vec![tracks[1]],
            ),
            (serde_json::json!({"vocalType":"vocal"}), vec![tracks[1]]),
            (
                serde_json::json!({"liked":true,"title":"%_\\","genre":"rock","mood":"chill","minBpm":120,"camelotKey":"8a","vocalType":"vocal"}),
                vec![tracks[1]],
            ),
        ];
        for (extra, expected) in cases {
            let mut rules =
                serde_json::json!({"artist":"Smart %_\\ Artist","order":"artist","limit":100});
            rules
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            sqlx::query("UPDATE music_collections SET rules=$2 WHERE id=$1")
                .bind(playlist)
                .bind(rules)
                .execute(pool)
                .await?;
            let page = open(users[1]).await?;
            assert_eq!(
                page.items.iter().map(|x| x.id).collect::<Vec<_>>(),
                expected
            );
        }
        let base = open(users[1]).await?;
        let action =
            serde_json::json!({"action":"append-collection","collection":collection,"next":false});
        assert_eq!(
            edit(
                pool,
                users[0],
                base.context.id,
                1,
                base.items[0].queue_id,
                action.clone()
            )
            .await
            .unwrap_err()
            .status,
            404
        );
        assert_eq!(
            edit(
                pool,
                users[1],
                base.context.id,
                2,
                base.items[0].queue_id,
                action.clone()
            )
            .await
            .unwrap_err()
            .status,
            409
        );
        let appended = edit(
            pool,
            users[1],
            base.context.id,
            1,
            base.items[0].queue_id,
            action,
        )
        .await?;
        assert_eq!(
            appended
                .items
                .iter()
                .map(|x| (x.id, x.occurrence_id))
                .collect::<Vec<_>>(),
            vec![(tracks[1], Some(tracks[1])); 2]
        );
        for bad in [
            serde_json::json!({}),
            serde_json::json!({"order":"random","limit":100}),
            serde_json::json!({"order":"artist","limit":100,"unknown":true}),
            serde_json::json!({"order":"artist","limit":100,"minYear":2022,"maxYear":2000}),
            serde_json::json!({"order":"artist","limit":100,"minBpm":130,"maxBpm":120}),
            serde_json::json!({"order":"artist","limit":100,"mood":"not-a-mood"}),
            serde_json::json!({"order":"artist","limit":100,"liked":"true"}),
            serde_json::json!({"order":"artist","limit":100,"artist":" padded "}),
            serde_json::json!({"order":"artist","limit":100,"unknown":"x".repeat(9000)}),
        ] {
            sqlx::query("UPDATE music_collections SET rules=$2 WHERE id=$1")
                .bind(playlist)
                .bind(bad)
                .execute(pool)
                .await?;
            assert_eq!(open(users[1]).await.unwrap_err().status, 400);
            assert_eq!(edit(pool, users[1], base.context.id, 2, base.items[0].queue_id,
                serde_json::json!({"action":"append-collection","collection":collection,"next":false})).await.unwrap_err().status, 400);
        }
        sqlx::query(
            "UPDATE music_members SET accepted=false WHERE collection_id=$1 AND user_id=$2",
        )
        .bind(playlist)
        .bind(users[1])
        .execute(pool)
        .await?;
        assert_eq!(open(users[1]).await.unwrap_err().status, 404);
        let artist = "🎵".repeat(200);
        let boundary_track: Uuid = sqlx::query_scalar("SELECT id FROM tracks WHERE artist=$1")
            .bind(&artist)
            .fetch_one(pool)
            .await?;
        sqlx::query("UPDATE music_collections SET rules=$2 WHERE id=$1")
            .bind(playlist)
            .bind(serde_json::json!({"artist":artist,"order":"artist","limit":100}))
            .execute(pool)
            .await?;
        let boundary = open(users[0]).await?;
        assert_eq!(
            boundary
                .items
                .iter()
                .map(|item| item.id)
                .collect::<Vec<_>>(),
            vec![boundary_track]
        );
        sqlx::query("UPDATE music_collections SET rules=$2 WHERE id=$1")
            .bind(playlist)
            .bind(serde_json::json!({"artist":format!("{artist}🎵"),"order":"artist","limit":100}))
            .execute(pool)
            .await?;
        assert_eq!(open(users[0]).await.unwrap_err().status, 400);
        sqlx::query("UPDATE music_collections SET rules='null'::jsonb WHERE id=$1")
            .bind(playlist)
            .execute(pool)
            .await?;
        sqlx::query("INSERT INTO music_entries(collection_id,track_id,position) VALUES($1,$2,0)")
            .bind(playlist)
            .bind(tracks[1])
            .execute(pool)
            .await?;
        let fixed = open(users[0]).await?;
        assert_eq!(fixed.items.len(), 1);
        assert_ne!(fixed.items[0].occurrence_id, Some(tracks[1]));
        Ok(())
    }

    async fn exercise_clear_and_restore(pool: &PgPool) -> Result<()> {
        let a: Uuid = sqlx::query_scalar("INSERT INTO users(email,name,password_hash) VALUES ('edit-clear@example.invalid','A','x') RETURNING id").fetch_one(pool).await?;
        let tracks: Vec<Uuid> = sqlx::query_scalar(
            "INSERT INTO tracks(title,artist,stage,existing_library_key,existing_file_path) VALUES
            ('A','Clear','ready','mint-fs:clear-a.mp3','/synthetic/music/clear-a.mp3'),
            ('B','Clear','ready','mint-fs:clear-b.mp3','/synthetic/music/clear-b.mp3'),
            ('C','Clear','ready','mint-fs:clear-c.mp3','/synthetic/music/clear-c.mp3') RETURNING id",
        )
        .fetch_all(pool)
        .await?;
        sqlx::query("INSERT INTO music_likes(user_id,track_id) SELECT $1,unnest($2::uuid[])")
            .bind(a)
            .bind(&tracks)
            .execute(pool)
            .await?;
        let open: QueueOpen = serde_json::from_value(
            serde_json::json!({"collection":{"kind":"native-liked","sort":"title"},"shuffle":false}),
        )?;
        let page = open_queue(pool, a, Path::new("/synthetic/music"), None, open).await?;
        let id = page.context.id;
        let current = page.items[0].queue_id;
        let before: Vec<Uuid> = page.items.iter().map(|x| x.queue_id).collect();
        let ids = |page: &QueuePage| page.items.iter().map(|x| x.queue_id).collect::<Vec<_>>();
        // A song can go behind the last one, and cleared songs come back once, in order.
        let page = edit(pool, a, id, 1, current, serde_json::json!({"action":"move","entryId":before[1],"before":before[2],"after":true})).await?;
        assert_eq!(ids(&page), [before[0], before[2], before[1]]);
        let cleared = edit(
            pool,
            a,
            id,
            2,
            current,
            serde_json::json!({"action":"clear"}),
        )
        .await?;
        assert_eq!((cleared.context.total, ids(&cleared)), (1, vec![current]));
        let from = cleared.cleared.expect("cleared songs are kept");
        let again = edit(
            pool,
            a,
            id,
            3,
            current,
            serde_json::json!({"action":"clear"}),
        )
        .await?;
        assert!(again.cleared.is_none());
        let restore = serde_json::json!({"action":"restore","from":from});
        let page = edit(pool, a, id, 4, current, restore.clone()).await?;
        assert_eq!(
            (page.context.total, ids(&page)),
            (3, vec![before[0], before[2], before[1]])
        );
        assert_eq!(
            edit(pool, a, id, 5, current, restore)
                .await
                .unwrap_err()
                .status,
            409
        );
        assert_eq!(
            edit(
                pool,
                a,
                id,
                5,
                current,
                serde_json::json!({"action":"restore","from":id})
            )
            .await
            .unwrap_err()
            .status,
            409
        );
        sqlx::query("DELETE FROM tracks WHERE id=ANY($1)")
            .bind(&tracks)
            .execute(pool)
            .await?;
        Ok(())
    }

    async fn exercise_edits(pool: &PgPool) -> Result<()> {
        let users: Vec<Uuid> = sqlx::query_scalar("INSERT INTO users(email,name,password_hash) VALUES ('edit-a@example.invalid','A','x'),('edit-b@example.invalid','B','x') RETURNING id").fetch_all(pool).await?;
        let (a, b) = (users[0], users[1]);
        let tracks: Vec<Uuid> = sqlx::query_scalar(
            "INSERT INTO tracks(title,artist,stage,existing_library_key,existing_file_path) VALUES
            ('A','Edit','ready','mint-fs:edit-a.mp3','/synthetic/music/edit-a.mp3'),
            ('B','Edit','ready','mint-fs:edit-b.mp3','/synthetic/music/edit-b.mp3'),
            ('C','Edit','ready','mint-fs:edit-c.mp3','/synthetic/music/edit-c.mp3'),
            ('Bad','Edit','ready',NULL,NULL) RETURNING id",
        )
        .fetch_all(pool)
        .await?;
        let page = open_queue(
            pool,
            a,
            Path::new("/synthetic/music"),
            None,
            input(false, None),
        )
        .await?;
        let id = page.context.id;
        let current = page.items[1].queue_id;
        let first = page.items[0].queue_id;
        let last = page.items[2].queue_id;
        assert_eq!(
            edit(
                pool,
                b,
                id,
                1,
                current,
                serde_json::json!({"action":"clear"})
            )
            .await
            .unwrap_err()
            .status,
            404
        );
        assert_eq!(
            edit(
                pool,
                a,
                id,
                2,
                current,
                serde_json::json!({"action":"clear"})
            )
            .await
            .unwrap_err()
            .status,
            409
        );
        assert_eq!(
            edit(
                pool,
                a,
                id,
                1,
                Uuid::nil(),
                serde_json::json!({"action":"clear"})
            )
            .await
            .unwrap_err()
            .status,
            409
        );
        assert_eq!(
            edit(
                pool,
                a,
                id,
                1,
                current,
                serde_json::json!({"action":"append","trackIds":[tracks[3]],"next":true})
            )
            .await
            .unwrap_err()
            .status,
            400
        );
        assert_eq!(
            edit(
                pool,
                a,
                id,
                1,
                current,
                serde_json::json!({"action":"move","entryId":first,"before":last})
            )
            .await
            .unwrap_err()
            .status,
            400
        );

        let page = edit(
            pool,
            a,
            id,
            1,
            current,
            serde_json::json!({"action":"append","trackIds":[tracks[0],tracks[0]],"next":true}),
        )
        .await?;
        assert_eq!(
            (
                page.context.revision,
                page.context.total,
                page.context.position
            ),
            (2, 5, 1)
        );
        assert_eq!(
            page.items.iter().map(|x| x.id).collect::<Vec<_>>(),
            vec![tracks[0], tracks[1], tracks[0], tracks[0], tracks[2]]
        );
        assert_ne!(page.items[2].queue_id, page.items[3].queue_id);
        let inserted = page.items[3].queue_id;
        let page = edit(
            pool,
            a,
            id,
            2,
            current,
            serde_json::json!({"action":"move","entryId":last,"before":inserted}),
        )
        .await?;
        assert_eq!(
            page.items.iter().map(|x| x.queue_id).collect::<Vec<_>>(),
            vec![first, current, page.items[2].queue_id, last, inserted]
        );
        let page = edit(
            pool,
            a,
            id,
            3,
            current,
            serde_json::json!({"action":"shuffle","enabled":true}),
        )
        .await?;
        assert_eq!(
            (page.items[0].queue_id, page.items[1].queue_id),
            (first, current)
        );
        let page = edit(
            pool,
            a,
            id,
            4,
            current,
            serde_json::json!({"action":"shuffle","enabled":false}),
        )
        .await?;
        assert_eq!(
            page.items.iter().map(|x| x.queue_id).collect::<Vec<_>>(),
            vec![first, current, page.items[2].queue_id, last, inserted]
        );
        let page = edit(
            pool,
            a,
            id,
            5,
            current,
            serde_json::json!({"action":"remove","entryId":first}),
        )
        .await?;
        assert_eq!((page.context.total, page.context.position), (4, 0));
        assert_eq!(
            edit(
                pool,
                a,
                id,
                6,
                current,
                serde_json::json!({"action":"remove","entryId":first})
            )
            .await
            .unwrap_err()
            .status,
            409
        );

        let playlist: Uuid = sqlx::query_scalar(
            "INSERT INTO music_collections(owner_id,title) VALUES($1,'Duplicates') RETURNING id",
        )
        .bind(a)
        .fetch_one(pool)
        .await?;
        let smart: Uuid = sqlx::query_scalar("INSERT INTO music_collections(owner_id,title,rules) VALUES($1,'Smart','{}'::jsonb) RETURNING id").bind(a).fetch_one(pool).await?;
        assert_eq!(edit(pool, a, id, 6, current, serde_json::json!({"action":"append-collection","collection":{"kind":"playlist","id":smart},"next":true})).await.unwrap_err().status, 400);
        let occurrences: Vec<Uuid> = sqlx::query_scalar("INSERT INTO music_entries(collection_id,track_id,position) VALUES($1,$2,0),($1,$2,1) RETURNING id").bind(playlist).bind(tracks[2]).fetch_all(pool).await?;
        let page = edit(pool, a, id, 6, current, serde_json::json!({"action":"append-collection","collection":{"kind":"playlist","id":playlist},"next":true})).await?;
        assert_eq!(page.context.total, 6);
        assert_eq!(page.items[1].occurrence_id, Some(occurrences[0]));
        assert_eq!(page.items[2].occurrence_id, Some(occurrences[1]));
        assert_ne!(page.items[1].queue_id, page.items[2].queue_id);
        let page = edit(
            pool,
            a,
            id,
            7,
            current,
            serde_json::json!({"action":"clear"}),
        )
        .await?;
        assert_eq!((page.context.total, page.context.position), (1, 0));
        let page = edit(
            pool,
            a,
            id,
            8,
            current,
            serde_json::json!({"action":"remove","entryId":current}),
        )
        .await?;
        assert_eq!(
            (page.context.total, page.context.position, page.items.len()),
            (0, 0, 0)
        );

        let page = open_queue(
            pool,
            a,
            Path::new("/synthetic/music"),
            None,
            input(false, None),
        )
        .await?;
        let id = page.context.id;
        let current = page.items[0].queue_id;
        let request: QueueEditRequest = serde_json::from_value(
            serde_json::json!({"revision":1,"currentId":current,"edit":{"action":"clear"}}),
        )?;
        let mut tx = pool.begin().await?;
        edit_queue_in(&mut tx, a, Path::new("/synthetic/music"), None, id, request).await?;
        assert_eq!(
            queue_page(pool, a, Path::new("/synthetic/music"), None, id, 0)
                .await?
                .context
                .total,
            3
        );
        tx.rollback().await?;
        assert_eq!(
            queue_page(pool, a, Path::new("/synthetic/music"), None, id, 0)
                .await?
                .context
                .revision,
            1
        );
        sqlx::query("UPDATE tracks SET stage='queued' WHERE id=$1")
            .bind(tracks[0])
            .execute(pool)
            .await?;
        assert_eq!(
            edit(
                pool,
                a,
                id,
                1,
                current,
                serde_json::json!({"action":"append","trackIds":[tracks[1]],"next":false})
            )
            .await
            .unwrap_err()
            .status,
            409
        );
        let revision: i32 = sqlx::query_scalar("SELECT revision FROM playback_queues WHERE id=$1")
            .bind(id)
            .fetch_one(pool)
            .await?;
        let count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM playback_queue_entries WHERE queue_id=$1")
                .bind(id)
                .fetch_one(pool)
                .await?;
        assert_eq!((revision, count), (1, 3));
        sqlx::query("UPDATE tracks SET stage='ready' WHERE id=$1")
            .bind(tracks[0])
            .execute(pool)
            .await?;
        let mut tx = pool.begin().await?;
        let request: QueueEditRequest = serde_json::from_value(
            serde_json::json!({"revision":1,"currentId":current,"edit":{"action":"clear"}}),
        )?;
        edit_queue_in(&mut tx, a, Path::new("/synthetic/music"), None, id, request).await?;
        let other_pool = pool.clone();
        let mut contender = tokio::spawn(async move {
            edit(
                &other_pool,
                a,
                id,
                1,
                current,
                serde_json::json!({"action":"clear"}),
            )
            .await
        });
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(200), &mut contender)
                .await
                .is_err()
        );
        tx.commit().await?;
        assert_eq!(contender.await?.unwrap_err().status, 409);

        assert_eq!(edit(pool, a, id, 2, current, serde_json::json!({"action":"append-collection","collection":{"kind":"playlist","id":Uuid::nil()},"next":false})).await.unwrap_err().status, 404);
        assert_eq!(
            edit(
                pool,
                a,
                id,
                2,
                current,
                serde_json::json!({"action":"append","trackIds":[],"next":false})
            )
            .await
            .unwrap_err()
            .status,
            400
        );
        assert_eq!(
            edit(
                pool,
                a,
                id,
                2,
                current,
                serde_json::json!({"action":"append","trackIds":vec![tracks[0]; 5001],"next":false})
            )
            .await
            .unwrap_err()
            .status,
            400
        );
        let page = edit(
            pool,
            a,
            id,
            2,
            current,
            serde_json::json!({"action":"append","trackIds":vec![tracks[0]; 5000],"next":false}),
        )
        .await?;
        assert_eq!(page.context.total, 5001);
        sqlx::query("INSERT INTO playback_queue_entries(queue_id,track_id,position,original_position) SELECT $1,$2,n,n FROM generate_series(5001,49999) n")
            .bind(id).bind(tracks[0]).execute(pool).await?;
        sqlx::query("UPDATE playback_queues SET total=50000 WHERE id=$1")
            .bind(id)
            .execute(pool)
            .await?;
        assert_eq!(
            edit(
                pool,
                a,
                id,
                3,
                current,
                serde_json::json!({"action":"append","trackIds":[tracks[0]],"next":false})
            )
            .await
            .unwrap_err()
            .status,
            400
        );
        assert_eq!(edit(pool, a, id, 3, current, serde_json::json!({"action":"append-collection","collection":{"kind":"library"},"next":false})).await.unwrap_err().status, 400);
        assert_eq!(
            queue_page(pool, a, Path::new("/synthetic/music"), None, id, 0)
                .await?
                .context
                .revision,
            3
        );
        Ok(())
    }

    async fn exercise_acquired(pool: &PgPool) -> Result<()> {
        let indexed = Path::new("/synthetic/music");
        let acquired = Path::new("/synthetic/acquired");
        let user: Uuid = sqlx::query_scalar("INSERT INTO users(email,name,password_hash) VALUES ('acquired@example.invalid','A','x') RETURNING id").fetch_one(pool).await?;
        let prefix = "/synthetic/acquired/";
        let mut remaining = 4097 - prefix.len();
        let mut longest_relative = String::new();
        while remaining > 255 {
            longest_relative.push_str(&"x".repeat(250));
            longest_relative.push('/');
            remaining -= 251;
        }
        longest_relative.push_str(&"x".repeat(remaining - 4));
        longest_relative.push_str(".mp3");
        type Case<'a> = (
            &'a str,
            Option<String>,
            Option<String>,
            Option<String>,
            bool,
        );
        let cases: Vec<Case<'_>> = vec![
            (
                "01 indexed",
                Some("mint-fs:original.flac".into()),
                Some("/synthetic/music/original.flac".into()),
                None,
                true,
            ),
            (
                "02 acquired",
                None,
                None,
                Some("/synthetic/acquired/song.MP3".into()),
                true,
            ),
            (
                "03 upgrade",
                Some("mint-fs:upgrade.flac".into()),
                Some("/synthetic/music/upgrade.flac".into()),
                Some("/synthetic/acquired/upgrade.wav".into()),
                true,
            ),
            (
                "04 existing acquired",
                None,
                Some("/synthetic/acquired/nested/song.opus".into()),
                None,
                true,
            ),
            (
                "05 sibling prefix",
                None,
                None,
                Some("/synthetic/acquired-other/song.mp3".into()),
                false,
            ),
            (
                "06 outside",
                None,
                None,
                Some("/other/song.mp3".into()),
                false,
            ),
            (
                "07 traversal",
                None,
                None,
                Some("/synthetic/acquired/../song.mp3".into()),
                false,
            ),
            (
                "08 dot",
                None,
                None,
                Some("/synthetic/acquired/./song.mp3".into()),
                false,
            ),
            (
                "09 separator",
                None,
                None,
                Some("/synthetic/acquired//song.mp3".into()),
                false,
            ),
            (
                "10 backslash",
                None,
                None,
                Some("/synthetic/acquired/x\\song.mp3".into()),
                false,
            ),
            (
                "11 control",
                None,
                None,
                Some("/synthetic/acquired/x\u{1}song.mp3".into()),
                false,
            ),
            (
                "12 unicode control",
                None,
                None,
                Some("/synthetic/acquired/x\u{85}song.mp3".into()),
                false,
            ),
            (
                "13 extension",
                None,
                None,
                Some("/synthetic/acquired/song.txt".into()),
                false,
            ),
            (
                "14 component length",
                None,
                None,
                Some(format!("/synthetic/acquired/{}.mp3", "x".repeat(252))),
                false,
            ),
            (
                "15 total length",
                None,
                None,
                Some(format!(
                    "/synthetic/acquired/{}/song.mp3",
                    vec!["x".repeat(250); 17].join("/")
                )),
                false,
            ),
            (
                "16 invalid selected",
                Some("mint-fs:fallback.mp3".into()),
                Some("/synthetic/music/fallback.mp3".into()),
                Some("/synthetic/acquired/../fallback.mp3".into()),
                false,
            ),
            (
                "17 empty selected",
                Some("mint-fs:empty.mp3".into()),
                Some("/synthetic/music/empty.mp3".into()),
                Some("".into()),
                false,
            ),
            (
                "18 invalid indexed",
                Some("mint-fs:actual.mp3".into()),
                Some("/synthetic/music/other.mp3".into()),
                None,
                false,
            ),
            (
                "19 relative",
                None,
                None,
                Some("synthetic/acquired/song.mp3".into()),
                false,
            ),
            (
                "20 over selected length",
                Some("mint-fs:ok.mp3".into()),
                Some("/synthetic/music/ok.mp3".into()),
                Some(format!("/synthetic/acquired/{}.mp3", "x".repeat(4100))),
                false,
            ),
            (
                "21 max path",
                None,
                None,
                Some(format!("{prefix}{longest_relative}")),
                true,
            ),
            (
                "22 literal root",
                None,
                None,
                Some("/synthetic/acq_%dir/song.mp3".into()),
                false,
            ),
            (
                "23 wildcard trap",
                None,
                None,
                Some("/synthetic/acq_Xdir/song.mp3".into()),
                false,
            ),
        ];
        let mut valid = Vec::new();
        let mut ids = Vec::new();
        for (title, key, existing, file, available) in cases {
            let id: Uuid = sqlx::query_scalar("INSERT INTO tracks(title,artist,stage,existing_library_key,existing_file_path,file_path) VALUES($1,'Artist','ready',$2,$3,$4) RETURNING id")
                .bind(title).bind(key).bind(existing).bind(file).fetch_one(pool).await?;
            ids.push(id);
            if available {
                valid.push(id);
            }
        }
        let no_acquired = open_queue(pool, user, indexed, None, input(false, None)).await?;
        assert_eq!(
            no_acquired
                .items
                .iter()
                .map(|item| item.id)
                .collect::<Vec<_>>(),
            vec![ids[0]]
        );
        let mut tx = pool.begin().await?;
        let no_root_append: QueueEditRequest = serde_json::from_value(serde_json::json!({
            "revision":1,"currentId":no_acquired.items[0].queue_id,
            "edit":{"action":"append","trackIds":[ids[1]],"next":false}
        }))?;
        assert_eq!(
            edit_queue_in(
                &mut tx,
                user,
                indexed,
                None,
                no_acquired.context.id,
                no_root_append
            )
            .await
            .unwrap_err()
            .status,
            400
        );
        tx.rollback().await?;
        let literal = open_queue(
            pool,
            user,
            indexed,
            Some(Path::new("/synthetic/acq_%dir")),
            input(false, None),
        )
        .await?;
        assert_eq!(
            literal.items.iter().map(|x| x.id).collect::<Vec<_>>(),
            vec![ids[0], ids[21]]
        );
        for invalid in [
            Path::new("/synthetic/music"),
            Path::new("/synthetic/music/nested"),
            Path::new("/synthetic/acquired/../outside"),
            Path::new("/"),
        ] {
            assert_eq!(
                open_queue(pool, user, indexed, Some(invalid), input(false, None))
                    .await
                    .unwrap_err()
                    .status,
                400
            );
        }
        assert_eq!(
            open_queue(
                pool,
                user,
                Path::new("/synthetic/./music"),
                Some(acquired),
                input(false, None)
            )
            .await
            .unwrap_err()
            .status,
            400
        );
        let selected_acquired = open_queue(
            pool,
            user,
            indexed,
            Some(acquired),
            input(false, Some(ids[1])),
        )
        .await?;
        assert_eq!(selected_acquired.context.position, 1);
        assert_eq!(selected_acquired.items[1].id, ids[1]);
        let page = open_queue(
            pool,
            user,
            indexed,
            Some(acquired),
            input(false, Some(ids[2])),
        )
        .await?;
        assert_eq!(
            page.items.iter().map(|item| item.id).collect::<Vec<_>>(),
            valid
        );
        assert_eq!(page.context.position, 2);
        let id = page.context.id;
        let current = page.items[2].queue_id;
        assert_eq!(
            queue_page(pool, user, indexed, None, id, 0)
                .await
                .unwrap_err()
                .status,
            409
        );
        assert_eq!(
            queue_page(pool, user, indexed, Some(acquired), id, 0)
                .await?
                .items
                .iter()
                .map(|x| x.id)
                .collect::<Vec<_>>(),
            valid
        );

        let edit_input = |revision, action| {
            serde_json::from_value::<QueueEditRequest>(
                serde_json::json!({"revision":revision,"currentId":current,"edit":action}),
            )
            .unwrap()
        };
        let mut tx = pool.begin().await?;
        let invalid = edit_input(
            1,
            serde_json::json!({"action":"append","trackIds":[ids[1],ids[15]],"next":true}),
        );
        assert_eq!(
            edit_queue_in(&mut tx, user, indexed, Some(acquired), id, invalid)
                .await
                .unwrap_err()
                .status,
            400
        );
        tx.rollback().await?;
        let mut tx = pool.begin().await?;
        let append = edit_input(
            1,
            serde_json::json!({"action":"append","trackIds":[ids[1],ids[2],ids[1]],"next":true}),
        );
        let page = edit_queue_in(&mut tx, user, indexed, Some(acquired), id, append).await?;
        tx.commit().await?;
        assert_eq!(
            page.items.iter().map(|x| x.id).collect::<Vec<_>>(),
            vec![ids[0], ids[1], ids[2], ids[1], ids[2], ids[1], ids[3], ids[20]]
        );
        assert_ne!(page.items[3].queue_id, page.items[5].queue_id);

        let playlist: Uuid = sqlx::query_scalar(
            "INSERT INTO music_collections(owner_id,title) VALUES($1,'Acquired') RETURNING id",
        )
        .bind(user)
        .fetch_one(pool)
        .await?;
        let occurrences: Vec<Uuid> = sqlx::query_scalar("INSERT INTO music_entries(collection_id,track_id,position) VALUES($1,$2,0),($1,$3,1),($1,$2,2) RETURNING id").bind(playlist).bind(ids[1]).bind(ids[2]).fetch_all(pool).await?;
        let mut tx = pool.begin().await?;
        let append = edit_input(
            2,
            serde_json::json!({"action":"append-collection","collection":{"kind":"playlist","id":playlist},"next":false}),
        );
        let page = edit_queue_in(&mut tx, user, indexed, Some(acquired), id, append).await?;
        tx.commit().await?;
        assert_eq!(
            page.items[8..]
                .iter()
                .map(|x| (x.id, x.occurrence_id))
                .collect::<Vec<_>>(),
            vec![
                (ids[1], Some(occurrences[0])),
                (ids[2], Some(occurrences[1])),
                (ids[1], Some(occurrences[2]))
            ]
        );
        sqlx::query("UPDATE tracks SET file_path='/synthetic/acquired/../upgrade.wav' WHERE id=$1")
            .bind(ids[2])
            .execute(pool)
            .await?;
        assert_eq!(
            queue_page(pool, user, indexed, Some(acquired), id, 0)
                .await
                .unwrap_err()
                .status,
            409
        );
        let mut tx = pool.begin().await?;
        let clear = edit_input(3, serde_json::json!({"action":"shuffle","enabled":false}));
        assert_eq!(
            edit_queue_in(&mut tx, user, indexed, Some(acquired), id, clear)
                .await
                .unwrap_err()
                .status,
            409
        );
        tx.rollback().await?;
        let revision: i32 = sqlx::query_scalar("SELECT revision FROM playback_queues WHERE id=$1")
            .bind(id)
            .fetch_one(pool)
            .await?;
        assert_eq!(revision, 3);
        Ok(())
    }

    #[tokio::test]
    #[ignore = "requires API_QUEUE_TEST_DATABASE_URL and CREATE DATABASE privileges"]
    async fn acquired_queue_contract() -> Result<()> {
        let input = std::env::var("API_QUEUE_TEST_DATABASE_URL")
            .context("API_QUEUE_TEST_DATABASE_URL is required")?;
        let mut url = test_url(&input)?;
        let admin = PgPoolOptions::new()
            .max_connections(1)
            .connect(url.as_str())
            .await
            .map_err(|_| anyhow::anyhow!("cannot connect to queue test database"))?;
        let nonce: Uuid = sqlx::query_scalar("SELECT gen_random_uuid()")
            .fetch_one(&admin)
            .await?;
        let db = format!("mint_queue_acquired_{}", nonce.simple());
        sqlx::query(&format!("CREATE DATABASE \"{db}\" TEMPLATE template0"))
            .execute(&admin)
            .await?;
        url.set_path(&db);
        let result = std::panic::AssertUnwindSafe(async {
            let pool = PgPoolOptions::new()
                .max_connections(8)
                .connect(url.as_str())
                .await
                .map_err(|_| anyhow::anyhow!("cannot connect to isolated queue test database"))?;
            let result = async {
                migrate(&pool).await?;
                exercise_acquired(&pool).await
            }
            .await;
            pool.close().await;
            result
        })
        .catch_unwind()
        .await;
        let cleanup = sqlx::query(&format!("DROP DATABASE \"{db}\" WITH (FORCE)"))
            .execute(&admin)
            .await;
        admin.close().await;
        cleanup.context("failed to drop isolated acquired queue database")?;
        match result {
            Ok(result) => result,
            Err(panic) => std::panic::resume_unwind(panic),
        }
    }

    #[tokio::test]
    #[ignore = "requires API_QUEUE_TEST_DATABASE_URL and CREATE DATABASE privileges"]
    async fn real_queue_edit_contract() -> Result<()> {
        let input = std::env::var("API_QUEUE_TEST_DATABASE_URL")
            .context("API_QUEUE_TEST_DATABASE_URL is required")?;
        let mut url = test_url(&input)?;
        let admin = PgPoolOptions::new()
            .max_connections(1)
            .connect(url.as_str())
            .await
            .map_err(|_| anyhow::anyhow!("cannot connect to queue test database"))?;
        let nonce: Uuid = sqlx::query_scalar("SELECT gen_random_uuid()")
            .fetch_one(&admin)
            .await?;
        let db = format!("mint_queue_edit_{}", nonce.simple());
        sqlx::query(&format!("CREATE DATABASE \"{db}\" TEMPLATE template0"))
            .execute(&admin)
            .await?;
        url.set_path(&db);
        let result = std::panic::AssertUnwindSafe(async {
            let pool = PgPoolOptions::new()
                .max_connections(8)
                .connect(url.as_str())
                .await
                .map_err(|_| anyhow::anyhow!("cannot connect to isolated queue test database"))?;
            let result = async {
                migrate(&pool).await?;
                exercise_clear_and_restore(&pool).await?;
                exercise_edits(&pool).await?;
                exercise_library_filters(&pool).await?;
                exercise_smart_queues(&pool).await
            }
            .await;
            pool.close().await;
            result
        })
        .catch_unwind()
        .await;
        let cleanup = sqlx::query(&format!("DROP DATABASE \"{db}\" WITH (FORCE)"))
            .execute(&admin)
            .await;
        admin.close().await;
        cleanup.context("failed to drop isolated queue edit test database")?;
        match result {
            Ok(result) => result,
            Err(panic) => std::panic::resume_unwind(panic),
        }
    }

    #[test]
    fn edit_schema_rejects_bad_shapes() {
        for value in [
            serde_json::json!({"revision":1,"currentId":Uuid::nil(),"edit":{"action":"append","trackIds":[]}}),
            serde_json::json!({"revision":1,"currentId":Uuid::nil(),"edit":{"action":"clear","unexpected":true}}),
            serde_json::json!({"revision":1,"currentId":Uuid::nil(),"edit":{"action":"unknown"}}),
        ] {
            assert!(
                serde_json::from_value::<QueueEditRequest>(value.clone()).is_err(),
                "{value}"
            );
        }
    }
}

mod http {
    use super::fixture;
    use anyhow::{ensure, Context, Result};
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
    use futures_util::FutureExt;
    use sha2::{Digest, Sha256};
    use sqlx::{postgres::PgPoolOptions, PgPool};
    use std::{
        path::{Path, PathBuf},
        process::{Child, Command, Stdio},
        time::Duration,
    };
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpStream,
        time::{sleep, timeout},
    };
    use uuid::Uuid;

    struct Process(Child);
    impl Drop for Process {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    struct Directory(PathBuf);
    impl Drop for Directory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn port() -> Result<u16> {
        Ok(std::net::TcpListener::bind("127.0.0.1:0")?
            .local_addr()?
            .port())
    }

    async fn ready(process: &mut Process, port: u16) -> Result<()> {
        timeout(Duration::from_secs(15), async {
            loop {
                ensure!(process.0.try_wait()?.is_none(), "test process exited");
                if TcpStream::connect(("127.0.0.1", port)).await.is_ok() {
                    return Ok(());
                }
                sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .context("test process did not start")?
    }

    fn command(binary: &str, dir: &PathBuf) -> Command {
        let mut command = Command::new(binary);
        command.env_clear().env("TMPDIR", dir);
        if let Some(library_path) = std::env::var_os("LD_LIBRARY_PATH") {
            command.env("LD_LIBRARY_PATH", library_path);
        }
        command.stdout(Stdio::null()).stderr(Stdio::null());
        command
    }

    async fn request(
        port: u16,
        method: &str,
        path: &str,
        headers: &str,
        body: &str,
    ) -> Result<(u16, String, serde_json::Value)> {
        let mut socket = TcpStream::connect(("127.0.0.1", port)).await?;
        let wire = format!(
            "{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Length: {}\r\n{headers}\r\n{body}",
            body.len()
        );
        socket.write_all(wire.as_bytes()).await?;
        let mut bytes = Vec::new();
        timeout(Duration::from_secs(15), socket.read_to_end(&mut bytes)).await??;
        let split = bytes
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .context("invalid HTTP response")?;
        let head = String::from_utf8(bytes[..split].to_vec())?;
        let status = head
            .split_whitespace()
            .nth(1)
            .context("missing HTTP status")?
            .parse()?;
        let json = serde_json::from_slice(&bytes[split + 4..]).context("invalid JSON response")?;
        Ok((status, head, json))
    }

    fn db_url(input: &str) -> Result<url::Url> {
        let url = fixture::process_url(input)?;
        let raw_path = input
            .split_once("://")
            .and_then(|(_, s)| s.split_once('/'))
            .map(|(_, p)| p);
        ensure!(
            raw_path == Some("mint_library_test"),
            "invalid test database path"
        );
        Ok(url)
    }

    async fn catalog_contract(
        pool: &PgPool,
        dir: &Path,
        port: u16,
        auth: &str,
        other: &str,
    ) -> Result<()> {
        let mut ids = Vec::new();
        for (index, title) in ["Café", "Café Remix", "Cafeteria"].iter().enumerate() {
            let filename = format!("catalog-{index}.flac");
            let id: Uuid = sqlx::query_scalar("INSERT INTO tracks(title,artist,album,codec,year,stage,existing_library_key,existing_file_path) VALUES($1,'Catalog %_\\ Team','Album %_\\','FLAC',2020,'ready',$2,$3) RETURNING id")
                .bind(title).bind(format!("mint-fs:{filename}")).bind(dir.join(filename).to_string_lossy().as_ref()).fetch_one(pool).await?;
            ids.push(id);
            sqlx::query("INSERT INTO track_analysis(track_id,result) VALUES($1,'{\"classification\":{\"genres\":[{\"name\":\"Rock\",\"subgenre\":\"Dream Pop\"}],\"moods\":[{\"name\":\"chill\"}],\"voiceInstrumental\":{\"label\":\"vocal\"}},\"tempo\":{\"bpm\":120},\"key\":{\"camelot\":\"8A\"}}')")
                .bind(id).execute(pool).await?;
        }
        let unsafe_id: Uuid = sqlx::query_scalar("INSERT INTO tracks(title,artist,album,stage,existing_library_key,existing_file_path) VALUES('Café','Catalog %_\\ Team','Album %_\\','ready','mint-fs:../unsafe.flac',$1) RETURNING id")
            .bind(dir.join("../unsafe.flac").to_string_lossy().as_ref()).fetch_one(pool).await?;
        let decoy: Uuid = sqlx::query_scalar("INSERT INTO tracks(title,artist,album,stage,existing_library_key,existing_file_path) VALUES('Café','Catalog XXX Team','Album XXX','ready','mint-fs:catalog-decoy.mp3',$1) RETURNING id")
            .bind(dir.join("catalog-decoy.mp3").to_string_lossy().as_ref()).fetch_one(pool).await?;
        let path = |pairs: &[(&str, &str)]| {
            let mut query = url::form_urlencoded::Serializer::new(String::new());
            query.extend_pairs(pairs);
            format!("/api/player/catalog?{}", query.finish())
        };
        let base = [
            ("q", "CAFÉ"),
            ("artist", "%_\\"),
            ("album", "%_\\"),
            ("codec", "flac"),
            ("minYear", "2020"),
            ("maxYear", "2020"),
            ("genre", "dream pop"),
            ("mood", "CHILL"),
            ("minBpm", "120"),
            ("maxBpm", "120"),
            ("camelotKey", "8a"),
            ("vocalType", "vocal"),
        ];
        let first = request(port, "GET", &path(&base), auth, "").await?;
        ensure!(
            first.0 == 200
                && first.2["total"] == 3
                && first.2["items"][0]["id"] == ids[0].to_string(),
            "ranked filtered catalog failed: {}",
            first.2
        );
        let shared = request(port, "GET", &path(&base), other, "").await?;
        ensure!(
            shared.0 == 200 && shared.2 == first.2,
            "shared library differs across users"
        );
        ensure!(request(port, "GET", &path(&base), "", "").await?.0 == 401);
        let mut paged = base.to_vec();
        paged.extend([("size", "1"), ("start", "1"), ("sort", "newest")]);
        let page = request(port, "GET", &path(&paged), auth, "").await?;
        ensure!(
            page.0 == 200
                && page.2["total"] == 3
                && page.2["start"] == 1
                && page.2["items"][0]["id"] == first.2["items"][1]["id"]
        );
        for start in ["1", "1e0", "0x1", "0b1", "0o1", "+1"] {
            let mut params = base.to_vec();
            params.extend([("size", "1e0"), ("start", start)]);
            let result = request(port, "GET", &path(&params), auth, "").await?;
            ensure!(
                result.0 == 200
                    && result.2["start"] == 1
                    && result.2["items"][0]["id"] == first.2["items"][1]["id"],
                "coerced start {start}"
            );
        }
        let mut params = base.to_vec();
        params.extend([("start", ""), ("size", "0x10")]);
        let result = request(port, "GET", &path(&params), auth, "").await?;
        ensure!(
            result.0 == 200
                && result.2["start"] == 0
                && result.2["items"].as_array().context("missing items")?.len() == 3
        );
        let duplicate = request(
            port,
            "GET",
            &path(&[
                ("q", "caff"),
                ("q", "café"),
                ("artist", "%_\\"),
                ("artist", "XXX"),
            ]),
            auth,
            "",
        )
        .await?;
        ensure!(
            duplicate.0 == 200
                && duplicate.2["total"] == 3
                && duplicate.2["items"][0]["id"] == ids[0].to_string()
        );
        let oversized = "🎵".repeat(101);
        ensure!(
            request(
                port,
                "GET",
                &path(&[("q", &oversized), ("q", "café")]),
                auth,
                ""
            )
            .await?
            .0 == 400
        );
        let query_boundary = format!("{}ca{}", "🎵".repeat(49), "🎵".repeat(49));
        let query_result = request(
            port,
            "GET",
            &path(&[("q", &query_boundary), ("artist", "%_\\")]),
            auth,
            "",
        )
        .await?;
        ensure!(query_result.0 == 200 && query_result.2["total"] == 3);
        for (key, value) in [
            ("artist", "%_\\"),
            ("album", "%_\\"),
            ("codec", "flac"),
            ("minYear", "2020"),
            ("maxYear", "2020"),
            ("genre", "rock"),
            ("mood", "chill"),
            ("minBpm", "120"),
            ("maxBpm", "120"),
            ("camelotKey", "8a"),
            ("vocalType", "vocal"),
        ] {
            let result = request(
                port,
                "GET",
                &path(&[("q", "café"), ("artist", "%_\\"), (key, value)]),
                auth,
                "",
            )
            .await?;
            ensure!(
                result.0 == 200 && result.2["total"] == 3,
                "filter {key} failed: {}",
                result.2
            );
        }
        let fuzzy = request(
            port,
            "GET",
            &path(&[("q", "caff"), ("artist", "%_\\")]),
            auth,
            "",
        )
        .await?;
        ensure!(fuzzy.0 == 200 && fuzzy.2["total"].as_i64().unwrap_or(0) > 0);
        let punctuation = request(port, "GET", "/api/player/catalog?q=%25%5F", auth, "").await?;
        ensure!(punctuation.0 == 200 && punctuation.2["total"] == 0);
        let grouped = request(
            port,
            "GET",
            &path(&[
                ("type", "album"),
                ("q", "cafe"),
                ("genre", "rock"),
                ("artist", "%_\\"),
            ]),
            auth,
            "",
        )
        .await?;
        ensure!(
            grouped.0 == 200
                && grouped.2["total"] == 1
                && grouped.2["items"][0]["title"] == "Album %_\\"
        );
        let artists = request(
            port,
            "GET",
            &path(&[
                ("type", "artist"),
                ("q", "cafe"),
                ("genre", "rock"),
                ("artist", "%_\\"),
            ]),
            auth,
            "",
        )
        .await?;
        ensure!(artists.0 == 200 && artists.2["total"] == 1);
        let artist_id = format!("ar_{}", URL_SAFE_NO_PAD.encode("Catalog %_\\ Team"));
        let scoped = request(
            port,
            "GET",
            &path(&[("kind", "artist"), ("id", &artist_id), ("q", "café")]),
            auth,
            "",
        )
        .await?;
        ensure!(scoped.0 == 200 && scoped.2["total"] == 3);
        let duplicates = request(
            port,
            "GET",
            &path(&[
                ("kind", "artist"),
                ("id", &artist_id),
                ("kind", "library"),
                ("id", "invalid"),
                ("q", "café"),
            ]),
            auth,
            "",
        )
        .await?;
        ensure!(
            duplicates.0 == 200
                && duplicates.2["total"] == 3
                && duplicates.2["title"] == "Catalog %_\\ Team"
        );
        if let Some(node) = std::env::var_os("API_TEST_NODE") {
            let cases = [
                path(&[
                    ("kind", "artist"),
                    ("id", &artist_id),
                    ("kind", "library"),
                    ("id", "invalid"),
                    ("q", "café"),
                    ("start", ""),
                    ("size", "0x10"),
                ]),
                path(&[
                    ("q", "caff"),
                    ("q", "café"),
                    ("artist", "%_\\"),
                    ("artist", "XXX"),
                    ("start", "1e0"),
                    ("size", "+1"),
                ]),
                path(&[("q", &query_boundary), ("artist", "%_\\")]),
            ];
            let script = r#"
                import { z } from "zod";
                import { collectionFromParams } from "./apps/web/src/lib/browser-catalog.ts";
                import { searchTerms } from "./packages/core/test-fixtures/catalog/catalog-search-terms.ts";
                import { collectionSchema } from "./packages/client/src/playback.ts";
                import { smartRulesSchema } from "./packages/core/src/music.ts";
                for (const [schema, make, limit] of [
                    [collectionSchema, n => ({kind:"library",query:"🎵".repeat(n)}), 100],
                    [collectionSchema, n => ({kind:"library",filters:{artist:"🎵".repeat(n)}}), 200],
                    [smartRulesSchema, n => ({artist:"🎵".repeat(n)}), 200],
                ]) {
                    if (!schema.safeParse(make(limit)).success || schema.safeParse(make(limit+1)).success)
                        throw new Error("unexpected Zod boundary");
                }
                const schema = z.object({
                    type: z.enum(["track","album","artist","playlist"]).default("track"),
                    sort: z.enum(["title","artist","album","newest"]).default("artist"),
                    kind: z.enum(["library","liked","native-liked","playlist","album","artist","spotify"]).default("library"),
                    id: z.string().optional(), q: z.string().max(100).optional(),
                    start: z.coerce.number().int().min(0).max(1_000_000).default(0),
                    size: z.coerce.number().int().min(1).max(500).default(100),
                });
                const cases = JSON.parse(process.argv[1]);
                console.log(JSON.stringify(cases.map(path => {
                    const params = new URL(path, "https://example.invalid").searchParams;
                    const query = schema.parse(Object.fromEntries(params));
                    const collection = collectionFromParams(params);
                    if (!collection.success) throw new Error("invalid collection");
                    return { collection: collection.data, q: query.q, start: query.start,
                        size: query.size, terms: searchTerms((query.q ?? "").slice(0,100)) };
                })));
            "#;
            let output = Command::new(node)
                .env_clear()
                .current_dir(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
                .args([
                    "--import",
                    "tsx",
                    "--input-type=module",
                    "-e",
                    script,
                    &serde_json::to_string(&cases)?,
                ])
                .output()?;
            ensure!(output.status.success(), "Node catalog parser unavailable");
            let expected: serde_json::Value = serde_json::from_slice(&output.stdout)?;
            ensure!(
                expected[0]["collection"]["kind"] == "artist"
                    && expected[0]["collection"]["id"] == artist_id
            );
            ensure!(
                expected[1]["collection"]["filters"]["artist"] == "%_\\"
                    && expected[1]["q"] == "café"
            );
            ensure!(expected[2]["terms"] == serde_json::json!(["ca"]));
            for (index, case) in cases.iter().enumerate() {
                let result = request(port, "GET", case, auth, "").await?;
                let remaining = 3_i64
                    - expected[index]["start"]
                        .as_i64()
                        .context("missing Node start")?;
                let count = remaining.min(
                    expected[index]["size"]
                        .as_i64()
                        .context("missing Node size")?,
                );
                ensure!(
                    result.0 == 200
                        && result.2["start"] == expected[index]["start"]
                        && result.2["total"] == 3
                        && result.2["items"]
                            .as_array()
                            .context("missing Rust items")?
                            .len()
                            == count as usize
                );
            }
        }
        ensure!(
            request(
                port,
                "GET",
                &path(&[("kind", "artist"), ("id", &artist_id), ("kind", "spotify")]),
                auth,
                ""
            )
            .await?
            .0 == 400
        );
        let album_id = format!(
            "al_{}",
            URL_SAFE_NO_PAD.encode(serde_json::to_vec(&["Catalog %_\\ Team", "Album %_\\"])?)
        );
        let scoped_album = request(
            port,
            "GET",
            &path(&[("kind", "album"), ("id", &album_id), ("q", "café")]),
            auth,
            "",
        )
        .await?;
        ensure!(scoped_album.0 == 200 && scoped_album.2["total"] == 3);
        for invalid in [
            "/api/player/catalog?minYear=2021&maxYear=2020",
            "/api/player/catalog?minBpm=150&maxBpm=100",
            "/api/player/catalog?minYear=0x%2B7d0",
            "/api/player/catalog?maxBpm=NaN",
            "/api/player/catalog?genre=rock&kind=liked",
            "/api/player/catalog?kind=spotify",
            "/api/player/catalog?unexpected=true",
        ] {
            ensure!(request(port, "GET", invalid, auth, "").await?.0 == 400);
        }
        ids.push(unsafe_id);
        ids.push(decoy);
        sqlx::query("DELETE FROM tracks WHERE id=ANY($1)")
            .bind(&ids)
            .execute(pool)
            .await?;
        Ok(())
    }

    async fn run(pool: &PgPool, url: &url::Url, suffix: Uuid) -> Result<()> {
        let hash = "$argon2id$v=19$m=19456,t=2,p=1$FluA6vs3xpXTbc+fZwBSoQ$EW9n4W2xnKsPSpR/b8un2yQbDc4fT3pg2qsb5KhiX5Y";
        sqlx::query(
            "INSERT INTO users(id,email,name,password_hash,status) VALUES
            ('10000000-0000-4000-8000-000000000001','queue-a@example.invalid','A',$1,'active'),
            ('10000000-0000-4000-8000-000000000002','queue-b@example.invalid','B',$1,'active')",
        )
        .bind(hash)
        .execute(pool)
        .await?;
        let dir = Directory(
            std::env::current_dir()?.join(format!("queue-edit-http-{}", suffix.simple())),
        );
        std::fs::create_dir(&dir.0)?;
        for (number, title) in [(1, "A"), (2, "B"), (3, "C")] {
            let path = dir.0.join(format!("{number}.mp3"));
            sqlx::query("INSERT INTO tracks(id,title,artist,stage,existing_library_key,existing_file_path) VALUES($1,$2,'Fixture','ready',$3,$4)")
                .bind(Uuid::parse_str(&format!("20000000-0000-4000-8000-{number:012}"))?)
                .bind(title).bind(format!("mint-fs:{number}.mp3")).bind(path.to_string_lossy().as_ref())
                .execute(pool).await?;
        }
        let (redis_port, media_port, api_port) = (port()?, port()?, port()?);
        ensure!(
            redis_port != media_port && redis_port != api_port && media_port != api_port,
            "fixture ports collided"
        );
        let mut redis = Process(
            command(&std::env::var("API_TEST_REDIS_SERVER")?, &dir.0)
                .args([
                    "--bind",
                    "127.0.0.1",
                    "--port",
                    &redis_port.to_string(),
                    "--save",
                    "",
                    "--appendonly",
                    "no",
                    "--dir",
                ])
                .arg(&dir.0)
                .spawn()?,
        );
        let mut media = Process(
            command(&std::env::var("API_TEST_MEDIA")?, &dir.0)
                .env("MUSIC_DIR", &dir.0)
                .env("MEDIA_GRPC_LISTEN", format!("127.0.0.1:{media_port}"))
                .spawn()?,
        );
        ready(&mut redis, redis_port).await?;
        ready(&mut media, media_port).await?;
        let mut api = Process(
            command(env!("CARGO_BIN_EXE_mint-native-api"), &dir.0)
                .env("DATABASE_URL", url.as_str())
                .env("REDIS_URL", format!("redis://127.0.0.1:{redis_port}/"))
                .env("MEDIA_GRPC_URL", format!("http://127.0.0.1:{media_port}"))
                .env("EXISTING_MUSIC_DIR", &dir.0)
                .env("PUBLIC_URL", "https://allowed.example")
                .env("LISTEN", format!("127.0.0.1:{api_port}"))
                .spawn()?,
        );
        ready(&mut api, api_port).await?;

        let acquired = Directory(
            std::env::current_dir()?.join(format!("queue-browser-acquired-{}", suffix.simple())),
        );
        std::fs::create_dir(&acquired.0)?;
        ensure!(
            !command(env!("CARGO_BIN_EXE_mint-native-api"), &dir.0)
                .env("MINT_API_BROWSER_QUEUE", "1")
                .status()?
                .success(),
            "invalid browser queue flag accepted"
        );
        sqlx::query("INSERT INTO tracks(id,title,artist,stage,file_path) VALUES ('20000000-0000-4000-8000-000000000004','Acquired','Fixture','ready',$1)")
            .bind(acquired.0.join("acquired.flac").to_string_lossy().as_ref())
            .execute(pool).await?;
        for (token, user) in [
            ("browser-a", "10000000-0000-4000-8000-000000000001"),
            ("browser-b", "10000000-0000-4000-8000-000000000002"),
            ("browser-read", "10000000-0000-4000-8000-000000000001"),
        ] {
            sqlx::query("INSERT INTO sessions(id,user_id,expires_at,user_agent) VALUES ($1,$2,now()+interval '1 hour','browser')")
                .bind(hex::encode(Sha256::digest(token.as_bytes())))
                .bind(Uuid::parse_str(user)?).execute(pool).await?;
        }
        let browser_port = port()?;
        let mut browser = Process(
            command(env!("CARGO_BIN_EXE_mint-native-api"), &dir.0)
                .env("DATABASE_URL", url.as_str())
                .env("REDIS_URL", format!("redis://127.0.0.1:{redis_port}/"))
                .env("MEDIA_GRPC_URL", format!("http://127.0.0.1:{media_port}"))
                .env("EXISTING_MUSIC_DIR", &dir.0)
                .env("MINT_API_ACQUIRED_DIR", &acquired.0)
                .env("MINT_API_BROWSER_QUEUE", "true")
                .env("PUBLIC_URL", "https://allowed.example")
                .env("ALLOWED_ORIGINS", "https://other.example/path")
                .env("LISTEN", format!("127.0.0.1:{browser_port}"))
                .spawn()?,
        );
        ready(&mut browser, browser_port).await?;
        let path = "/api/player/queue";
        let open = r#"{"collection":{"kind":"library"},"shuffle":false}"#;
        let cookie = "Cookie: mint_session=browser-a\r\n";
        let post = "Cookie: mint_session=browser-a\r\nOrigin: https://allowed.example\r\nContent-Type: application/json\r\n";
        ensure!(request(api_port, "POST", path, post, open).await?.0 == 404);
        let denied = request(
            browser_port,
            "POST",
            path,
            "Origin: https://allowed.example\r\nContent-Type: application/json\r\n",
            open,
        )
        .await?;
        ensure!(
            denied.0 == 401
                && denied
                    .1
                    .to_ascii_lowercase()
                    .contains("cache-control: private, no-store")
        );
        for headers in [
            "Cookie: mint_session=browser-a\r\nContent-Type: application/json\r\n",
            "Cookie: mint_session=browser-a\r\nOrigin: https://evil.example\r\nContent-Type: application/json\r\n",
            "Cookie: mint_session=browser-a\r\nOrigin: https://allowed.example\r\nOrigin: https://evil.example\r\nContent-Type: application/json\r\n",
        ] {
            ensure!(request(browser_port, "POST", path, headers, open).await?.0 == 403);
        }
        ensure!(request(browser_port, "POST", path, "Authorization: Bearer browser-a\r\nOrigin: https://allowed.example\r\nContent-Type: application/json\r\n", open).await?.0 == 401);
        ensure!(
            request(
                browser_port,
                "POST",
                path,
                "Cookie: mint_session=browser-a\r\nOrigin: https://allowed.example\r\n",
                open
            )
            .await?
            .0 == 400
        );
        ensure!(request(browser_port, "POST", path, post, r#"{"collection":{"kind":"playlist","id":"10000000-0000-0000-0000-000000000001"},"shuffle":false}"#).await?.0 == 400);
        ensure!(request(browser_port, "POST", path, post, "{").await?.0 == 400);
        ensure!(
            request(browser_port, "POST", path, post, &"x".repeat(300_001))
                .await?
                .0
                == 413
        );
        let unsupported = r#"{"collection":{"kind":"spotify","id":"10000000-0000-4000-8000-000000000001"},"shuffle":false}"#;
        ensure!(
            request(browser_port, "POST", path, post, unsupported)
                .await?
                .0
                == 400
        );
        ensure!(
            request(
                browser_port,
                "POST",
                path,
                post,
                r#"{"collection":{"kind":"library","filters":{"minYear":2025,"maxYear":2000}},"shuffle":false}"#
            )
            .await?
            .0 == 400
        );
        let filtered_collection =
            serde_json::json!({"kind":"library","query":"B","filters":{"artist":"fixture"}});
        let filtered = request(
            browser_port,
            "POST",
            path,
            post,
            &serde_json::json!({"collection":filtered_collection,"shuffle":false}).to_string(),
        )
        .await?;
        ensure!(
            filtered.0 == 200
                && filtered.2["context"]["total"] == 1
                && filtered.2["items"][0]["id"] == "20000000-0000-4000-8000-000000000002"
        );
        let filtered_path = format!(
            "{path}/{}",
            filtered.2["context"]["id"]
                .as_str()
                .context("missing filtered queue id")?
        );
        let filtered_edit = serde_json::json!({"revision":1,"currentId":filtered.2["items"][0]["queueId"],"edit":{"action":"append-collection","collection":filtered_collection,"next":false}}).to_string();
        ensure!(request(browser_port,"POST",&filtered_path,"Cookie: mint_session=browser-b\r\nOrigin: https://allowed.example\r\nContent-Type: application/json\r\n",&filtered_edit).await?.0 == 404);
        let appended = request(browser_port, "POST", &filtered_path, post, &filtered_edit).await?;
        ensure!(
            appended.0 == 200
                && appended.2["context"]["total"] == 2
                && appended.2["items"][0]["id"] == appended.2["items"][1]["id"]
        );
        ensure!(
            request(browser_port, "POST", &filtered_path, post, &filtered_edit)
                .await?
                .0
                == 409
        );
        let smart_id: Uuid = sqlx::query_scalar("INSERT INTO music_collections(owner_id,title,rules) VALUES('10000000-0000-4000-8000-000000000001','Smart',$1) RETURNING id")
            .bind(serde_json::json!({"title":"B","order":"artist","limit":100})).fetch_one(pool).await?;
        let smart_collection = serde_json::json!({"kind":"playlist","id":smart_id});
        let smart_open = request(
            browser_port,
            "POST",
            path,
            post,
            &serde_json::json!({"collection":smart_collection,"shuffle":false}).to_string(),
        )
        .await?;
        ensure!(
            smart_open.0 == 200
                && smart_open.2["context"]["total"] == 1
                && smart_open.2["items"][0]["occurrenceId"]
                    == "20000000-0000-4000-8000-000000000002"
        );
        let smart_path = format!(
            "{path}/{}",
            smart_open.2["context"]["id"]
                .as_str()
                .context("missing smart queue id")?
        );
        let smart_edit = serde_json::json!({"revision":1,"currentId":smart_open.2["items"][0]["queueId"],"edit":{"action":"append-collection","collection":smart_collection,"next":false}}).to_string();
        ensure!(request(browser_port,"POST",&smart_path,"Cookie: mint_session=browser-b\r\nOrigin: https://allowed.example\r\nContent-Type: application/json\r\n",&smart_edit).await?.0 == 404);
        let smart_appended = request(browser_port, "POST", &smart_path, post, &smart_edit).await?;
        ensure!(smart_appended.0 == 200 && smart_appended.2["context"]["total"] == 2);
        ensure!(
            request(browser_port, "POST", &smart_path, post, &smart_edit)
                .await?
                .0
                == 409
        );
        let opened = request(browser_port, "POST", path, post, open).await?;
        ensure!(
            opened.0 == 200
                && opened
                    .1
                    .to_ascii_lowercase()
                    .contains("cache-control: private, no-store"),
            "open: {}",
            opened.2
        );
        ensure!(opened.2["context"]["total"] == 4 && opened.2["context"]["revision"] == 1);
        let acquired_item = opened.2["items"]
            .as_array()
            .context("missing items")?
            .iter()
            .find(|item| item["id"] == "20000000-0000-4000-8000-000000000004")
            .context("missing acquired track")?;
        ensure!(acquired_item.get("thumb").is_none());
        let id = opened.2["context"]["id"].as_str().context("missing id")?;
        let current = opened.2["items"][0]["queueId"]
            .as_str()
            .context("missing entry")?;
        let queue_path = format!("{path}/{id}");
        ensure!(
            request(
                browser_port,
                "GET",
                &format!("{queue_path}?position=100"),
                cookie,
                ""
            )
            .await?
            .2["context"]["position"]
                == 3
        );
        for position in ["", "1.0", "1e0", "0x1"] {
            let response = request(
                browser_port,
                "GET",
                &format!("{queue_path}?position={position}"),
                cookie,
                "",
            )
            .await?;
            ensure!(
                response.0 == 200
                    && response.2["context"]["position"] == if position.is_empty() { 0 } else { 1 }
            );
        }
        ensure!(
            request(
                browser_port,
                "GET",
                &format!("{queue_path}?position=1.5"),
                cookie,
                ""
            )
            .await?
            .0 == 400
        );
        ensure!(
            request(
                browser_port,
                "GET",
                &queue_path,
                "Cookie: mint_session=browser-b\r\n",
                ""
            )
            .await?
            .0 == 404
        );
        let edit = serde_json::json!({"revision":1,"currentId":current,"edit":{"action":"append","trackIds":["20000000-0000-4000-8000-000000000004"],"next":true}}).to_string();
        ensure!(request(browser_port, "POST", &queue_path, "Cookie: mint_session=browser-b\r\nOrigin: https://allowed.example\r\nContent-Type: application/json\r\n", &edit).await?.0 == 404);
        let edited = request(browser_port, "POST", &queue_path, post, &edit).await?;
        ensure!(
            edited.0 == 200
                && edited.2["context"]["revision"] == 2
                && edited.2["context"]["total"] == 5
        );
        ensure!(
            request(browser_port, "POST", &queue_path, post, &edit)
                .await?
                .0
                == 409
        );
        let mut browser_lock = pool.begin().await?;
        sqlx::query("SELECT id FROM playback_queues WHERE id=$1 FOR UPDATE")
            .bind(Uuid::parse_str(id)?)
            .fetch_one(&mut *browser_lock)
            .await?;
        let path_copy = queue_path.clone();
        let clear = serde_json::json!({"revision":2,"currentId":current,"edit":{"action":"clear"}})
            .to_string();
        let blocked =
            tokio::spawn(
                async move { request(browser_port, "POST", &path_copy, post, &clear).await },
            );
        timeout(Duration::from_secs(8), async {
            loop {
                let waiting: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE datname=current_database() AND wait_event_type='Lock' AND query LIKE '%FROM playback_queues%FOR UPDATE%')").fetch_one(pool).await?;
                if waiting { return Ok::<(), sqlx::Error>(()); }
                sleep(Duration::from_millis(25)).await;
            }
        }).await.context("browser edit did not wait for queue lock")??;
        let revoke_pool = pool.clone();
        let revoke = tokio::spawn(async move {
            sqlx::query("DELETE FROM sessions WHERE id=$1")
                .bind(hex::encode(Sha256::digest(b"browser-a")))
                .execute(&revoke_pool)
                .await
        });
        sleep(Duration::from_millis(150)).await;
        ensure!(
            !revoke.is_finished(),
            "session revocation bypassed mutation guard"
        );
        browser_lock.rollback().await?;
        ensure!(timeout(Duration::from_secs(8), blocked).await???.0 == 200);
        timeout(Duration::from_secs(8), revoke).await???;
        ensure!(
            request(browser_port, "GET", &smart_path, cookie, "")
                .await?
                .0
                == 401
        );
        ensure!(
            request(browser_port, "POST", &smart_path, post, &smart_edit)
                .await?
                .0
                == 401
        );
        ensure!(
            request(browser_port, "GET", &queue_path, cookie, "")
                .await?
                .0
                == 401
        );
        ensure!(
            request(browser_port, "POST", &queue_path, post, &edit)
                .await?
                .0
                == 401
        );

        sqlx::query("INSERT INTO sessions(id,user_id,expires_at) VALUES($1,'10000000-0000-4000-8000-000000000001',now()+interval '1 hour')")
            .bind(hex::encode(Sha256::digest(b"browser-a"))).execute(pool).await?;
        let auth = post.to_owned();
        let other_auth = "Cookie: mint_session=browser-b\r\nOrigin: https://allowed.example\r\nContent-Type: application/json\r\n".to_owned();
        catalog_contract(pool, &dir.0, browser_port, &auth, &other_auth).await?;
        let base = "/api/player/queue";
        let tracks = [
            "20000000-0000-4000-8000-000000000001",
            "20000000-0000-4000-8000-000000000002",
            "20000000-0000-4000-8000-000000000003",
        ];
        let open = serde_json::json!({"collection":{"kind":"library"},"shuffle":false,"trackId":tracks[1]}).to_string();
        let opened = request(
            browser_port,
            "POST",
            base,
            &format!("{auth}Origin: https://allowed.example\r\n"),
            &open,
        )
        .await?;
        ensure!(
            opened.0 == 200
                && opened
                    .1
                    .to_ascii_lowercase()
                    .contains("cache-control: private, no-store")
                && opened
                    .1
                    .to_ascii_lowercase()
                    .contains("access-control-allow-origin: https://allowed.example"),
            "queue open failed: {}",
            opened.0
        );
        ensure!(
            opened.2["context"]["revision"] == 1
                && opened.2["context"]["total"] == 3
                && opened.2["context"]["position"] == 1
        );
        let id = opened.2["context"]["id"]
            .as_str()
            .context("missing queue id")?;
        let path = format!("{base}/{id}");
        let current = opened.2["items"][1]["queueId"]
            .as_str()
            .context("missing current occurrence")?;
        let first_id = opened.2["items"][0]["queueId"]
            .as_str()
            .context("missing first occurrence")?;
        let original_last = opened.2["items"][2]["queueId"]
            .as_str()
            .context("missing last occurrence")?;
        let edit = |revision, current: &str, action: serde_json::Value| {
            serde_json::json!({"revision":revision,"currentId":current,"edit":action}).to_string()
        };
        let append = edit(
            1,
            current,
            serde_json::json!({"action":"append","trackIds":[tracks[2],tracks[0],tracks[0]],"next":true}),
        );
        ensure!(
            request(
                browser_port,
                "POST",
                &path,
                "Content-Type: application/json\r\n",
                &append
            )
            .await?
            .0 == 401
        );
        ensure!(
            request(
                browser_port,
                "POST",
                &path,
                &format!("{auth}Origin: https://evil.example\r\n"),
                &append
            )
            .await?
            .0 == 403
        );
        ensure!(
            request(
                browser_port,
                "POST",
                &path,
                &format!("{auth}Origin: null\r\n"),
                &append
            )
            .await?
            .0 == 403
        );
        ensure!(
            request(browser_port, "POST", &path, &auth, &"x".repeat(300_001))
                .await?
                .0
                == 413
        );
        ensure!(
            request(browser_port, "POST", &path, &other_auth, &append)
                .await?
                .0
                == 404
        );
        let mut read_lock = pool.begin().await?;
        sqlx::query("LOCK TABLE tracks IN ACCESS EXCLUSIVE MODE")
            .execute(&mut *read_lock)
            .await?;
        let read_path = queue_path.clone();
        let pending = tokio::spawn(async move {
            request(
                browser_port,
                "GET",
                &read_path,
                "Cookie: mint_session=browser-read\r\n",
                "",
            )
            .await
        });
        timeout(Duration::from_secs(8), async {
                loop {
                    let waiting: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE datname=current_database() AND wait_event_type='Lock' AND query LIKE '%source_occurrence_id%')").fetch_one(pool).await?;
                    if waiting { return Ok::<(), sqlx::Error>(()); }
                    sleep(Duration::from_millis(25)).await;
                }
        }).await.context("browser page did not wait for track lock")??;
        sqlx::query("DELETE FROM sessions WHERE id=$1")
            .bind(hex::encode(Sha256::digest(b"browser-read")))
            .execute(pool)
            .await?;
        read_lock.rollback().await?;
        ensure!(
            timeout(Duration::from_secs(8), pending).await???.0 == 401,
            "revoked browser read returned data"
        );
        ensure!(
            request(
                browser_port,
                "POST",
                &path,
                &auth,
                &edit(2, current, serde_json::json!({"action":"clear"}))
            )
            .await?
            .0 == 409
        );
        ensure!(
            request(
                browser_port,
                "POST",
                &path,
                &auth,
                r#"{"revision":1,"edit":{"action":"clear"}}"#,
            )
            .await?
            .0 == 400
        );
        ensure!(
            request(
                browser_port,
                "POST",
                &path,
                &auth,
                &edit(
                    1,
                    "00000000-0000-4000-8000-000000000099",
                    serde_json::json!({"action":"clear"})
                )
            )
            .await?
            .0 == 409
        );
        ensure!(
            request(
                browser_port,
                "POST",
                &format!("{base}/not-a-uuid"),
                &auth,
                &append
            )
            .await?
            .0 == 400
        );
        ensure!(
            request(
                browser_port,
                "POST",
                &format!("{base}/{}", id.replace('-', "")),
                &auth,
                &append
            )
            .await?
            .0 == 400
        );
        let invalid = "20000000000040008000000000000001";
        for body in [
            edit(1, invalid, serde_json::json!({"action":"clear"})),
            edit(
                1,
                current,
                serde_json::json!({"action":"append","trackIds":[invalid],"next":true}),
            ),
            edit(
                1,
                current,
                serde_json::json!({"action":"remove","entryId":invalid}),
            ),
            edit(
                1,
                current,
                serde_json::json!({"action":"move","entryId":invalid,"before":original_last}),
            ),
            edit(
                1,
                current,
                serde_json::json!({"action":"move","entryId":original_last,"before":invalid}),
            ),
            edit(
                1,
                current,
                serde_json::json!({"action":"append-collection","collection":{"kind":"playlist","id":invalid},"next":true}),
            ),
        ] {
            ensure!(
                request(browser_port, "POST", &path, &auth, &body).await?.0 == 400,
                "noncanonical ID accepted"
            );
        }
        let result = request(browser_port, "POST", &path, &auth, &append).await?;
        ensure!(
            result.0 == 200
                && result
                    .1
                    .to_ascii_lowercase()
                    .contains("cache-control: private, no-store"),
            "append failed: {}",
            result.0
        );
        ensure!(
            result.2["context"]["revision"] == 2
                && result.2["context"]["position"] == 1
                && result.2["context"]["total"] == 6
        );
        let items = result.2["items"].as_array().context("missing items")?;
        ensure!(
            items
                .iter()
                .map(|x| x["id"].as_str().unwrap_or(""))
                .collect::<Vec<_>>()
                == vec![tracks[0], tracks[1], tracks[2], tracks[0], tracks[0], tracks[2]]
        );
        let inserted = items[3]["queueId"]
            .as_str()
            .context("missing appended occurrence")?;
        ensure!(inserted != items[4]["queueId"] && inserted != first_id);
        let moved = request(
            browser_port,
            "POST",
            &path,
            &auth,
            &edit(
                2,
                current,
                serde_json::json!({"action":"move","entryId":original_last,"before":inserted}),
            ),
        )
        .await?;
        ensure!(moved.0 == 200 && moved.2["context"]["revision"] == 3);
        ensure!(
            moved.2["items"]
                .as_array()
                .context("missing items")?
                .iter()
                .map(|x| x["id"].as_str().unwrap_or(""))
                .collect::<Vec<_>>()
                == vec![tracks[0], tracks[1], tracks[2], tracks[2], tracks[0], tracks[0]]
        );
        let removed = request(
            browser_port,
            "POST",
            &path,
            &auth,
            &edit(
                3,
                current,
                serde_json::json!({"action":"remove","entryId":first_id}),
            ),
        )
        .await?;
        ensure!(
            removed.0 == 200
                && removed.2["context"]["revision"] == 4
                && removed.2["context"]["position"] == 0
                && removed.2["context"]["total"] == 5
        );
        let fetched = request(
            browser_port,
            "GET",
            &format!("{path}?position=0"),
            &auth,
            "",
        )
        .await?;
        ensure!(
            fetched.0 == 200 && fetched.2 == removed.2,
            "edited order did not persist"
        );
        ensure!(
            request(browser_port, "POST", &path, &auth, &append)
                .await?
                .0
                == 409,
            "stale edit accepted"
        );

        let mut lock = pool.begin().await?;
        sqlx::query("SELECT id FROM playback_queues WHERE id=$1 FOR UPDATE")
            .bind(Uuid::parse_str(id)?)
            .fetch_one(&mut *lock)
            .await?;
        let auth_copy = auth.clone();
        let path_copy = path.clone();
        let clear = edit(4, current, serde_json::json!({"action":"clear"}));
        let blocked = tokio::spawn(async move {
            request(browser_port, "POST", &path_copy, &auth_copy, &clear).await
        });
        timeout(Duration::from_secs(8), async {
            loop {
                let waiting: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE datname=current_database() AND wait_event_type='Lock' AND query LIKE '%FROM playback_queues%FOR UPDATE%')").fetch_one(pool).await?;
                if waiting { return Ok::<(), sqlx::Error>(()); }
                sleep(Duration::from_millis(25)).await;
            }
        }).await.context("edit did not wait for queue lock")??;
        let revocation_pool = pool.clone();
        let revocation = tokio::spawn(async move {
            sqlx::query("UPDATE users SET status='disabled' WHERE id='10000000-0000-4000-8000-000000000001'").execute(&revocation_pool).await
        });
        sleep(Duration::from_millis(150)).await;
        ensure!(
            !revocation.is_finished(),
            "membership revocation bypassed mutation guard"
        );
        lock.rollback().await?;
        let completed = timeout(Duration::from_secs(8), blocked).await???.0;
        ensure!(completed == 200, "guarded edit failed: {completed}");
        timeout(Duration::from_secs(8), revocation).await???;
        let rejected = request(
            browser_port,
            "POST",
            &path,
            &auth,
            &edit(5, current, serde_json::json!({"action":"clear"})),
        )
        .await?;
        ensure!(rejected.0 == 401, "revoked member could edit");
        let state: (i32, i32) =
            sqlx::query_as("SELECT revision,total FROM playback_queues WHERE id=$1")
                .bind(Uuid::parse_str(id)?)
                .fetch_one(pool)
                .await?;
        ensure!(state == (5, 1), "revoked mutation changed queue");
        Ok(())
    }

    #[tokio::test]
    #[ignore = "requires API_TEST_DATABASE_URL, task-owned Redis and media binaries"]
    async fn queue_edit_http_contract() -> Result<()> {
        let input =
            std::env::var("API_TEST_DATABASE_URL").context("API_TEST_DATABASE_URL is required")?;
        let mut url = db_url(&input)?;
        let admin = PgPoolOptions::new()
            .max_connections(1)
            .connect(url.as_str())
            .await
            .map_err(|_| anyhow::anyhow!("cannot connect to queue test database"))?;
        let nonce: Uuid = sqlx::query_scalar("SELECT gen_random_uuid()")
            .fetch_one(&admin)
            .await?;
        let db = format!("mint_queue_http_{}", nonce.simple());
        sqlx::query(&format!("CREATE DATABASE \"{db}\" TEMPLATE template0"))
            .execute(&admin)
            .await?;
        url.set_path(&db);
        let result = std::panic::AssertUnwindSafe(async {
            let pool = PgPoolOptions::new()
                .max_connections(8)
                .connect(url.as_str())
                .await
                .map_err(|_| anyhow::anyhow!("cannot connect to isolated queue test database"))?;
            let result = async {
                fixture::process_migrate(&pool).await?;
                run(&pool, &url, nonce).await
            }
            .await;
            pool.close().await;

            result
        })
        .catch_unwind()
        .await;
        let cleanup = sqlx::query(&format!("DROP DATABASE \"{db}\" WITH (FORCE)"))
            .execute(&admin)
            .await;
        admin.close().await;
        cleanup.context("failed to drop isolated queue HTTP database")?;
        match result {
            Ok(result) => result,
            Err(panic) => std::panic::resume_unwind(panic),
        }
    }
}
