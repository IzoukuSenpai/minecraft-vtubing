# Modele de pose embarque

MoveNet SinglePose **Lightning**, au format ONNX, embarque dans le binaire (`include_bytes!`).

- Fichier : `movenet_singlepose_lightning.onnx`
- Source : https://huggingface.co/Xenova/movenet-singlepose-lightning
  (fichier `onnx/model.onnx`, commit `ed0f314bb7356fd1dbf1e4f52c2d40791bf6534f`), converti de
  TensorFlow par tf2onnx (opset 11) ; poids de Google (MoveNet).
- Licence : Apache-2.0 (fiche du depot : `license: apache-2.0`), voir `MODEL-LICENSE`.
- Taille : 9413268 octets
- SHA-256: 1ad4f8d6c2f776a9967db3993c9ca740bc350104f9d37c151dc183fc29a464ad
  (identique a l'empreinte LFS publiee par Hugging Face pour ce commit)
- Entree : `input`, int32, forme `[1, 192, 192, 3]` (NHWC, RGB, valeurs 0..255)
- Sortie : `output_0`, float32, forme `[1, 1, 17, 3]` : pour chacun des 17 points
  (ordre COCO), `[y, x, score]` normalises 0..1 dans l'image carree d'entree.

Ne jamais remplacer ce fichier sans mettre a jour l'empreinte ici ; le test
`model_bytes_match_pinned_hash` compare le binaire embarque a la ligne `SHA-256:` ci-dessus.
