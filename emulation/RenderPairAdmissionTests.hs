{-# LANGUAGE GHC2021 #-}
{-# LANGUAGE OverloadedStrings #-}

-- | Admission behaviour: a complete matching receipt of either role binds and reuses, and a changed,
-- partial, wrong-role or wrong-input receipt refuses.
module Main (main) where

import Control.Monad (forM_, unless)
import qualified Data.Aeson as J
import qualified Data.Aeson.Key as K
import qualified Data.Aeson.KeyMap as KM
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as BL
import Data.Either (isLeft)
import qualified Data.Text as T
import Data.Word (Word32)
import Emulation.RenderPairAdmission
import System.Directory
  ( createDirectoryIfMissing
  , doesDirectoryExist
  , doesFileExist
  , doesPathExist
  , getTemporaryDirectory
  , listDirectory
  , removeDirectoryRecursive
  , removeFile
  )
import System.Exit (exitFailure)
import System.FilePath ((</>))
import System.Posix.Process (getProcessID)

check :: String -> Bool -> IO Bool
check label good = do
  putStrLn ((if good then "ok   " else "FAIL ") ++ label)
  pure good

expectLeft :: String -> Either String a -> IO Bool
expectLeft label result = check label (isLeft result)

accepts :: String -> Either String a -> IO Bool
accepts label result = case result of
  Right _ -> check label True
  Left problem -> putStrLn ("     " ++ problem) >> check label False

main :: IO ()
main = do
  temporary <- getTemporaryDirectory
  pid <- getProcessID
  let root = temporary </> ("render-pair-admission-tests-" ++ show pid)
  removeIfPresent root
  createDirectoryIfMissing True root
  composed <- composedTests (root </> "composed")
  noPush <- noPushTests (root </> "no-push")
  removeDirectoryRecursive root
  unless (and (composed ++ noPush)) exitFailure
  putStrLn ("render pair admission tests passed: " ++ show (length composed + length noPush))

removeIfPresent :: FilePath -> IO ()
removeIfPresent path = do
  present <- doesPathExist path
  directory <- doesDirectoryExist path
  if not present then pure () else if directory then removeDirectoryRecursive path else removeFile path

sdk :: FilePath
sdk = "/nix/store/pfra9jndlp55cmxpjav11yskidbzg1pi-fujimod-xm1-0.1.0"

nandBytes, bootRomBytes, runBytes :: B.ByteString
nandBytes = B.pack [8, 9]
bootRomBytes = B.pack [10, 11]
runBytes = B.pack [12, 13]

observationBytes :: B.ByteString
observationBytes = "{\"phase\":\"render-baseline\",\"trace_hits\":[]}\n"

-- | The route fields every receipt carries: one segment and its observation document.
routeFields :: [(K.Key, J.Value)]
routeFields =
  [ "trajectory_failure" J..= (Nothing :: Maybe T.Text)
  , "observations" J..= [J.object
      [ "phase" J..= ("render-baseline" :: T.Text), "path" J..= ("e2e-observation-0.json" :: FilePath)
      , "sha256" J..= digestBytes observationBytes, "bytes" J..= (fromIntegral (B.length observationBytes) :: Integer)
      , "trace_hits" J..= J.object
          [ "schema" J..= (1 :: Int), "path" J..= ("e2e-observation-0.json" :: FilePath)
          , "sha256" J..= digestBytes observationBytes, "count" J..= (0 :: Int) ] ]]
  , "phases" J..= [J.object ["name" J..= ("segment render-baseline" :: T.Text)]] ]

sessionFor :: FilePath -> B.ByteString -> J.Value
sessionFor directory dat = J.object
  [ "checkpoint" J..= J.object ["directory" J..= (directory </> ("checkpoint-" ++ replicate 64 'b'))]
  , "inputs" J..= J.object
      [ "installed_dat" J..= digestBytes dat, "adjustment_nand" J..= digestBytes nandBytes
      , "boot_rom" J..= digestBytes bootRomBytes, "run_document" J..= digestBytes runBytes
      , "model" J..= ("model" :: T.Text), "procedure" J..= ("procedure" :: T.Text) ] ]

-- | Writes the cohort's shared inputs and the receipt's session and observation; returns the expected
-- identity for `boot` with `firmware` as the role's DAT.
writeCohort :: FilePath -> FilePath -> B.ByteString -> FilePath -> Boot -> IO Expected
writeCohort directory receipt dat firmware boot = do
  let write name bytes = B.writeFile (directory </> name) bytes
  createDirectoryIfMissing True receipt
  write "nand.bin" nandBytes
  write "bootrom.bin" bootRomBytes
  write "run.json" runBytes
  write "trajectory.json" (B.pack [14, 16])
  writeFile (directory </> "FujiModPaths.hs") (unlines
    [ "fujimodRamPushBridge = \"" ++ sdk ++ "/bin/fujimod-xm1-ram-push\""
    , "fujimodRun = \"" ++ sdk ++ "/share/fujimod-xm1/xm1-150.json\"" ])
  BL.writeFile (receipt </> "emulator-session.json") (J.encode (sessionFor directory dat) <> "\n")
  BL.writeFile (receipt </> "e2e-modal-observation.json") "{}\n"
  BL.writeFile (receipt </> "e2e-execution-watch.json") "{}\n"
  B.writeFile (receipt </> "e2e-observation-0.json") observationBytes
  trajectorySha <- digestFile (directory </> "trajectory.json")
  pure Expected
    { expectedName = "route", expectedSourceCommit = "2ef924c6", expectedHeadCommit = "13d92acd"
    , expectedSdk = sdk, expectedFujiModPaths = directory </> "FujiModPaths.hs"
    , expectedTrajectory = directory </> "trajectory.json", expectedTrajectorySha = trajectorySha
    , expectedFirmware = firmware, expectedNand = directory </> "nand.bin"
    , expectedBootRom = directory </> "bootrom.bin", expectedRunDocument = directory </> "run.json"
    , expectedPins = Nothing, expectedBoot = boot }

copyTreeForTest :: FilePath -> FilePath -> IO ()
copyTreeForTest source destination = do
  createDirectoryIfMissing True destination
  entries <- listDirectory source
  forM_ entries $ \name -> do
    let from = source </> name
        to = destination </> name
    directory <- doesDirectoryExist from
    if directory
      then copyTreeForTest from to
      else B.readFile from >>= B.writeFile to

replaceObjectField :: B.ByteString -> T.Text -> J.Value -> B.ByteString
replaceObjectField bytes name value = case J.eitherDecodeStrict' bytes of
  Right (J.Object fields) -> BL.toStrict (J.encode (J.Object (KM.insert (K.fromText name) value fields)) <> "\n")
  _ -> bytes

-- | A fresh unadmitted copy of `receipt` named `name`, with `change` applied, bound against `expected`.
rebindCopy :: Expected -> FilePath -> FilePath -> (FilePath -> IO ()) -> IO (Either String ReceiptIdentity)
rebindCopy expected receipt copy change = do
  copyTreeForTest receipt copy
  removeIfPresent (copy </> "admission.json")
  change copy
  bindReceipt expected copy

-- | Checks any admitted receipt passes: reuse, and refusal of a changed, partial or mismatched receipt.
admissionChecks :: String -> FilePath -> Expected -> FilePath -> IO [Bool]
admissionChecks label directory expected receipt = do
  bound <- bindReceipt expected receipt >>= accepts (label ++ " complete matching receipt binds")
  written <- doesFileExist (receipt </> "admission.json") >>= check (label ++ " bind writes its admission record")
  reused <- verifyReceipt expected receipt >>= accepts (label ++ " admitted receipt reuses")
  rebound <- bindReceipt expected receipt >>= expectLeft (label ++ " an admitted receipt does not bind again")
  let copy name = directory </> name
  copyTreeForTest receipt (copy "prior-schema")
  priorBytes <- B.readFile (copy "prior-schema" </> "admission.json")
  B.writeFile (copy "prior-schema" </> "admission.json") (replaceObjectField priorBytes "schema" (J.toJSON (2 :: Word32)))
  prior <- verifyReceipt expected (copy "prior-schema") >>= expectLeft (label ++ " schema-2 admission record refuses reuse")
  copyTreeForTest receipt (copy "tampered")
  B.appendFile (copy "tampered" </> "e2e-observation-0.json") "\n"
  tampered <- verifyReceipt expected (copy "tampered") >>= expectLeft (label ++ " tampered observation document refuses reuse")
  copyTreeForTest receipt (copy "changed")
  B.appendFile (copy "changed" </> "e2e-result.json") "\n"
  changed <- verifyReceipt expected (copy "changed") >>= expectLeft (label ++ " changed receipt file refuses reuse")
  let observations rows path = do
        bytes <- B.readFile (path </> "e2e-result.json")
        B.writeFile (path </> "e2e-result.json") (case J.eitherDecodeStrict' bytes of
          Right (J.Object fields) -> BL.toStrict (J.encode (J.Object (maybe (KM.delete "observations" fields)
            (\list -> KM.insert "observations" (J.toJSON list) fields) rows)) <> "\n")
          _ -> bytes)
  missingList <- rebindCopy expected receipt (copy "list-missing") (observations (Nothing :: Maybe [J.Value]))
    >>= expectLeft (label ++ " missing observation list refuses")
  emptyList <- rebindCopy expected receipt (copy "list-empty") (observations (Just ([] :: [J.Value])))
    >>= expectLeft (label ++ " empty observation list refuses")
  partial <- rebindCopy expected receipt (copy "partial") (\path -> removeFile (path </> "e2e-observation-0.json"))
    >>= expectLeft (label ++ " partial receipt refuses")
  wrongTrajectory <- either (ioError . userError) pure (parseDigest (T.replicate 64 "0")) >>= \zero ->
    rebindCopy expected { expectedTrajectorySha = zero } receipt (copy "wrong-trajectory") (const (pure ()))
      >>= expectLeft (label ++ " wrong trajectory refuses")
  pure [bound, written, reused, rebound, prior, tampered, changed, missingList, emptyList, partial, wrongTrajectory]

-- | A composed owned role binds its DAT, bank ELF and publications, shares the stock cohort's other pins,
-- and admits only a qualified composed route of that image.
composedTests :: FilePath -> IO [Bool]
composedTests directory = do
  let receipt = directory </> "receipt"
      write name bytes = B.writeFile (directory </> name) bytes
      datBytes = B.pack [31, 32, 33]
      elfBytes = B.pack [0x7f, 0x45, 0x4c, 0x46, 1, 1, 1, 9]
      publicationsBytes = "[{\"address\":12562472,\"old\":3912060912,\"new\":3942286267}]\n" :: B.ByteString
      result fetches reached intact = J.object (routeFields ++
        [ "outcome" J..= ("qualified-composed-route" :: T.Text)
        , "fetch_guard" J..= J.object ["forbidden_fetch_count" J..= (fetches :: Int)]
        , "halt" J..= J.object ["reached" J..= (reached :: Bool)]
        , "engine_stack" J..= J.object ["band_intact" J..= (intact :: Bool)] ])
      binding elf = J.object
        [ "dat_sha256" J..= digestBytes datBytes
        , "image" J..= J.object
            [ "elf_sha256" J..= digestBytes elf, "publications_sha256" J..= digestBytes publicationsBytes
            , "rows" J..= [J.object ["address" J..= ("0x00bfb028" :: T.Text)]] ] ]
      composed = ComposedInputs (digestBytes datBytes) (directory </> "bank.elf") (digestBytes elfBytes)
        (directory </> "publications.json") (digestBytes publicationsBytes)
  createDirectoryIfMissing True directory
  write "candidate.DAT" datBytes
  write "bank.elf" elfBytes
  write "publications.json" publicationsBytes
  expected <- writeCohort directory receipt datBytes (directory </> "candidate.DAT") (ComposedImage composed)
  BL.writeFile (receipt </> "e2e-result.json") (J.encode (result 0 False True) <> "\n")
  BL.writeFile (receipt </> "e2e-composed-binding.json") (J.encode (binding elfBytes) <> "\n")
  common <- admissionChecks "composed" directory expected receipt
  let stockPins dat nand = InputPins (digestBytes dat) (digestBytes nand) (digestBytes bootRomBytes) (digestBytes runBytes)
        (ModelId "model") (ProcedureId "procedure")
      rebound name file value = rebindCopy expected receipt (directory </> name)
        (\copy -> BL.writeFile (copy </> file) (J.encode value <> "\n"))
  otherImage <- verifyReceipt expected { expectedBoot = ComposedImage composed { composedPublications = digestBytes "[]" } } receipt
    >>= expectLeft "composed admission refuses another image's publications"
  cohort <- verifyInputs expected { expectedPins = Just (stockPins (B.pack [5, 6, 7]) nandBytes) }
    >>= accepts "composed role shares the stock cohort's pins but its firmware"
  otherNand <- verifyInputs expected { expectedPins = Just (stockPins (B.pack [5, 6, 7]) (B.pack [1])) }
    >>= expectLeft "composed role refuses a cohort with another NAND"
  write "altered.elf" (elfBytes <> B.singleton 0)
  alteredElf <- verifyInputs expected { expectedBoot = ComposedImage composed { composedElfPath = directory </> "altered.elf" } }
    >>= expectLeft "composed inputs refuse an altered ELF"
  stockDat <- verifyInputs expected { expectedFirmware = directory </> "nand.bin" }
    >>= expectLeft "composed inputs refuse a firmware other than the composed DAT"
  asStock <- verifyReceipt expected { expectedBoot = NoPushStock (digestBytes datBytes) } receipt
    >>= expectLeft "a composed admission does not admit the stock role"
  refused <- mapM (\(label, name, file, value) -> rebound name file value >>= expectLeft label)
    [ ("composed route with a guarded fetch refuses", "fetched", "e2e-result.json", result 1 False True)
    , ("composed route that reached the halt site refuses", "halted", "e2e-result.json", result 0 True True)
    , ("composed route with a written stack band refuses", "band", "e2e-result.json", result 0 False False)
    , ("composed receipt binding another ELF refuses", "other-elf", "e2e-composed-binding.json", binding (elfBytes <> B.singleton 1))
    , ("composed receipt booting another DAT refuses", "other-dat", "emulator-session.json", sessionFor directory (B.pack [5, 6, 7])) ]
  pure (common ++ [otherImage, cohort, otherNand, alteredElf, stockDat, asStock] ++ refused)

-- | The stock role's fresh-boot no-push receipt of the stock DAT, and the receipts of other kinds it must not admit.
noPushTests :: FilePath -> IO [Bool]
noPushTests directory = do
  let receipt = directory </> "receipt"
      write name bytes = B.writeFile (directory </> name) bytes
      datBytes = B.pack [41, 42, 43]
      stockDat = digestBytes datBytes
      noPushResult outcome = J.object (["session" J..= ("fresh-boot-no-push" :: T.Text), "outcome" J..= (outcome :: T.Text)] ++ routeFields)
      pushedResult = J.object (["outcome" J..= ("candidate-qualified" :: T.Text)] ++ routeFields)
      composedResult = J.object (routeFields ++
        [ "outcome" J..= ("qualified-composed-route" :: T.Text)
        , "fetch_guard" J..= J.object ["forbidden_fetch_count" J..= (0 :: Int)]
        , "halt" J..= J.object ["reached" J..= False]
        , "engine_stack" J..= J.object ["band_intact" J..= True] ])
  createDirectoryIfMissing True directory
  write "FWUP0002.DAT" datBytes
  write "candidate.DAT" (B.pack [31, 32, 33])
  expected <- writeCohort directory receipt datBytes (directory </> "FWUP0002.DAT") (NoPushStock stockDat)
  BL.writeFile (receipt </> "e2e-result.json") (J.encode (noPushResult "qualified-stock-route") <> "\n")
  common <- admissionChecks "no-push" directory expected receipt
  let rebound name files = rebindCopy expected receipt (directory </> name)
        (\copy -> forM_ files $ \(file, value) -> BL.writeFile (copy </> file) (J.encode value <> "\n"))
  otherDat <- verifyInputs expected { expectedFirmware = directory </> "candidate.DAT" }
    >>= expectLeft "no-push inputs refuse a firmware other than the stock DAT"
  refused <- mapM (\(label, name, files) -> rebound name files >>= expectLeft label)
    [ ("a pushed stock receipt passed as the no-push stock role refuses", "pushed", [("e2e-result.json", pushedResult)])
    , ( "a composed receipt passed as the no-push stock role refuses", "composed"
      , [ ("e2e-result.json", composedResult)
        , ("e2e-composed-binding.json", J.object ["dat_sha256" J..= stockDat, "image" J..= J.object []]) ] )
    , ("a failed no-push route refuses", "failed", [("e2e-result.json", noPushResult "failed-stock-route")])
    , ("a no-push receipt booting another DAT refuses", "other-dat", [("emulator-session.json", sessionFor directory (B.pack [31, 32, 33]))]) ]
  pure (common ++ [otherDat] ++ refused)
