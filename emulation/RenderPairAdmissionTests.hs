{-# LANGUAGE GHC2021 #-}
{-# LANGUAGE OverloadedStrings #-}

-- | Admission behaviour: a complete matching receipt binds and reuses, and a changed, partial,
-- wrong-role or wrong-input receipt refuses. The review-packet import path is exercised against a
-- synthetic packet.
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
  , createDirectoryLink
  , doesDirectoryExist
  , doesFileExist
  , doesPathExist
  , getCurrentDirectory
  , getTemporaryDirectory
  , listDirectory
  , removeDirectoryRecursive
  , removeFile
  , setCurrentDirectory
  )
import System.Exit (exitFailure)
import System.FilePath ((</>), takeDirectory, takeFileName)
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

data Fixture = Fixture
  { fixtureRoot :: FilePath
  , fixtureReceipt :: FilePath
  , fixtureExpected :: Expected
  }

-- | The owned role's installed publication vector.
data OwnedVector = RenderSeamsVector | RenderFrameVector deriving (Eq)

vectorTag :: OwnedVector -> T.Text
vectorTag RenderSeamsVector = "modal75,menu-engine,render"
vectorTag RenderFrameVector = "modal75,menu-engine,render,render-frame"

vectorPublications :: OwnedVector -> Int
vectorPublications RenderSeamsVector = 228
vectorPublications RenderFrameVector = 240

main :: IO ()
main = do
  temporary <- getTemporaryDirectory
  pid <- getProcessID
  let root = temporary </> ("render-pair-admission-tests-" ++ show pid)
  removeIfPresent root
  createDirectoryIfMissing True root
  results <- concat <$> mapM (runRoot root)
    [("stock", StockRole, RenderSeamsVector), ("owned", OwnedRole, RenderSeamsVector), ("owned-frame", OwnedRole, RenderFrameVector)]
  composed <- composedTests (root </> "composed")
  noPush <- noPushTests (root </> "no-push")
  removeDirectoryRecursive root
  unless (and (results ++ composed ++ noPush)) exitFailure
  putStrLn ("render pair admission tests passed: " ++ show (length results + length composed + length noPush))

removeIfPresent :: FilePath -> IO ()
removeIfPresent path = do
  present <- doesPathExist path
  directory <- doesDirectoryExist path
  if not present then pure () else if directory then removeDirectoryRecursive path else removeFile path

runRoot :: FilePath -> (String, Role, OwnedVector) -> IO [Bool]
runRoot root (label, role, vector) = do
  let directory = root </> label
      receipt = directory </> "receipt"
  createDirectoryIfMissing True receipt
  fixture <- buildFixture directory receipt role vector
  original <- getCurrentDirectory
  setCurrentDirectory directory
  bound <- bindReceipt (fixtureExpected fixture) receipt GuestRun
  admitted <- accepts (label ++ " complete matching receipt binds") bound
  admissionFile <- doesFileExist (receipt </> "admission.json")
  admittedFile <- check (label ++ " bind writes its admission record") admissionFile
  reused <- verifyReceipt (fixtureExpected fixture) receipt
  reusedOk <- accepts (label ++ " admitted receipt reuses") reused
  priorSchema <- priorSchemaAdmission fixture receipt
  priorSchemaOk <- expectLeft (label ++ " schema-1 admission record refuses reuse") priorSchema
  let tamperedReceipt = fixtureRoot fixture </> "tampered-observation"
  copyTreeForTest receipt tamperedReceipt
  B.appendFile (tamperedReceipt </> "e2e-observation-0.json") "\n"
  tampered <- verifyReceipt (fixtureExpected fixture) tamperedReceipt
  tamperedOk <- expectLeft (label ++ " tampered observation document refuses reuse") tampered
  missingList <- observationListControl fixture receipt Nothing
  missingListOk <- expectLeft (label ++ " missing observation list refuses reuse") missingList
  emptyList <- observationListControl fixture receipt (Just [])
  emptyListOk <- expectLeft (label ++ " empty observation list refuses reuse") emptyList
  changed <- mutateAndVerify fixture receipt "e2e-result.json" (\bytes -> bytes <> "\n")
  changedOk <- expectLeft (label ++ " changed receipt file refuses reuse") changed
  missing <- partialReceipt fixture
  missingOk <- expectLeft (label ++ " partial receipt refuses") missing
  wrongTrajectory <- wrongTrajectoryDigest fixture receipt
  wrongTrajectoryOk <- expectLeft (label ++ " wrong trajectory refuses") wrongTrajectory
  wrongRole <- wrongRoleReceipt fixture receipt
  wrongRoleOk <- expectLeft (label ++ " wrong role shape refuses") wrongRole
  malformed <- badSourceIdentity fixture "{\"a\": 1}\n"
  malformedOk <- expectLeft (label ++ " malformed source identity refuses") malformed
  empty <- badSourceIdentity fixture "{}\n"
  emptyOk <- expectLeft (label ++ " empty source identity refuses") empty
  prelinkedBase <- if role == OwnedRole then verifyInputs ((fixtureExpected fixture) { expectedPrelinkedBase = Just 0xc40008 }) else pure (Right ())
  prelinkedBaseOk <- if role == OwnedRole then expectLeft (label ++ " wrong prelinked base refuses") prelinkedBase else pure True
  prelinkedSize <- if role == OwnedRole then verifyInputs ((fixtureExpected fixture) { expectedPrelinkedSize = Just 33 }) else pure (Right ())
  prelinkedSizeOk <- if role == OwnedRole then expectLeft (label ++ " wrong prelinked size refuses") prelinkedSize else pure True
  mutatedPrelinked <- badPrelinked fixture mutatePrelinkedManifest
  mutatedPrelinkedOk <- if role == OwnedRole
    then expectLeft (label ++ " mutated prelinked manifest refuses") mutatedPrelinked
    else pure True
  unboundSources <- if role == OwnedRole then badPrelinkedFile fixture "ram-push-manifest.json" mutateRenderSources else pure (Right ())
  unboundSourcesOk <- if role == OwnedRole
    then expectLeft (label ++ " prelinked manifest render source identity refuses") unboundSources
    else pure True
  alteredElf <- if role == OwnedRole then badPrelinkedFile fixture "kernel.elf" (\bytes -> bytes <> B.singleton 0) else pure (Right ())
  alteredElfOk <- if role == OwnedRole then expectLeft (label ++ " altered prelinked ELF refuses") alteredElf else pure True
  alteredRuntime <- if role == OwnedRole then badPrelinkedFile fixture "runtime.bin" (\bytes -> bytes <> B.singleton 0) else pure (Right ())
  alteredRuntimeOk <- if role == OwnedRole then expectLeft (label ++ " altered prelinked runtime refuses") alteredRuntime else pure True
  alteredInput <- if role == OwnedRole then badPrelinkedFile fixture "bank-allowlist-input.json" (\bytes -> bytes <> B.singleton 0) else pure (Right ())
  alteredInputOk <- if role == OwnedRole then expectLeft (label ++ " altered allowlist input refuses") alteredInput else pure True
  alteredReport <- if role == OwnedRole then badPrelinkedFile fixture "bank-allowlist-report.json" (\bytes -> bytes <> B.singleton 0) else pure (Right ())
  alteredReportOk <- if role == OwnedRole then expectLeft (label ++ " altered allowlist report refuses") alteredReport else pure True
  alteredProof <- if role == OwnedRole then badPrelinkedFile fixture "bank-allowlist-proof.json" mutateProofAnalysis else pure (Right ())
  alteredProofOk <- if role == OwnedRole then expectLeft (label ++ " altered allowlist proof refuses") alteredProof else pure True
  alteredChecker <- if role == OwnedRole then badPrelinkedFile fixture "bank-allowlist-proof.json" mutateProofChecker else pure (Right ())
  alteredCheckerOk <- if role == OwnedRole then expectLeft (label ++ " altered allowlist checker refuses") alteredChecker else pure True
  alteredArchive <- if role == OwnedRole then badArchive fixture else pure (Right ())
  alteredArchiveOk <- if role == OwnedRole then expectLeft (label ++ " altered owned archive refuses") alteredArchive else pure True
  alteredSource <- if role == OwnedRole then badSourceIdentityDigest fixture else pure (Right ())
  alteredSourceOk <- if role == OwnedRole then expectLeft (label ++ " altered source identity refuses") alteredSource else pure True
  unboundSidecar <- if role == OwnedRole then badSourceIdentityBytes fixture else pure (Right ())
  unboundSidecarOk <- if role == OwnedRole then expectLeft (label ++ " source sidecar bytes are not bound to the manifest") unboundSidecar else pure True
  missingChecker <- if role == OwnedRole then verifyInputs ((fixtureExpected fixture) { expectedChecker = Just (fixtureRoot fixture </> "missing-checker") }) else pure (Right ())
  missingCheckerOk <- if role == OwnedRole then expectLeft (label ++ " missing allowlist checker refuses") missingChecker else pure True
  failingReport <- if role == OwnedRole then badPrelinkedFailingReport fixture else pure (Right ())
  failingReportOk <- if role == OwnedRole then expectLeft (label ++ " failing EnforceAllowlist report refuses") failingReport else pure True
  imported <- importSynthetic root label fixture
  let other = if vector == RenderSeamsVector then RenderFrameVector else RenderSeamsVector
  sameVectorOk <- if role == OwnedRole
    then rebindWithVector fixture receipt "same-vector" vector >>= accepts (label ++ " copied receipt with its own lifetime vector binds")
    else pure True
  crossedOk <- if role == OwnedRole
    then rebindWithVector fixture receipt "crossed-vector" other >>= expectLeft (label ++ " lifetime vector differing from the relinked manifest refuses")
    else pure True
  let mismatchedOutcome = if role == StockRole then "qualified-scoped-lifetime-diagnostic" else "candidate-qualified"
  refused <- mapM (\(control, name, key, replacement) -> do
    let path = receipt </> name
    bytes <- B.readFile path
    value <- either (ioError . userError) pure (J.eitherDecodeStrict' bytes)
    changedValue <- case value of
      J.Object fields -> pure (J.Object (KM.insert key replacement fields))
      _ -> ioError (userError "receipt fixture is not an object")
    BL.writeFile path (J.encode changedValue)
    result <- bindReceipt (fixtureExpected fixture) receipt GuestRun
    B.writeFile path bytes
    expectLeft (label ++ " " ++ control ++ " refuses") result)
    [ ("mismatched qualification", "e2e-result.json", "outcome", J.String mismatchedOutcome)
    , ("missing lifetime coverage", "e2e-modal-observation.json", "whole_installed_lifetime_coverage", J.Bool False)
    ]
  setCurrentDirectory original
  pure ([admitted, admittedFile, reusedOk, priorSchemaOk, tamperedOk, missingListOk, emptyListOk, unboundSidecarOk, unboundSourcesOk, changedOk, missingOk, wrongTrajectoryOk, wrongRoleOk, malformedOk, emptyOk, prelinkedBaseOk, prelinkedSizeOk, mutatedPrelinkedOk
       , alteredElfOk, alteredRuntimeOk, alteredInputOk, alteredReportOk, alteredProofOk, alteredCheckerOk, alteredArchiveOk, alteredSourceOk, missingCheckerOk, failingReportOk, imported, sameVectorOk, crossedOk] ++ refused)

-- | Binds a fresh copy of the receipt whose lifetime request and permit carry `vector`, consistently.
rebindWithVector :: Fixture -> FilePath -> FilePath -> OwnedVector -> IO (Either String ReceiptIdentity)
rebindWithVector fixture receipt name vector = do
  let copy = fixtureRoot fixture </> name </> takeFileName receipt
  copyTreeForTest receipt copy
  removeIfPresent (copy </> "admission.json")
  BL.writeFile (copy </> "e2e-modal-observation.json") (J.encode (modalObservation True vector) <> "\n")
  bindReceipt (fixtureExpected fixture) copy GuestRun

modalObservation :: Bool -> OwnedVector -> J.Value
modalObservation verified vector =
  let variant = if verified then vectorTag vector else "standard"
      publications = if verified then vectorPublications vector else 223
      entries = if verified then [J.object ["controller" J..= (75 :: Word32)]] else []
  in J.object
        [ "task_identity_verified" J..= verified
        , "whole_installed_lifetime_coverage" J..= True
        , "request" J..= J.object
            [ "lifetime" J..= J.object
                [ "bank_variant" J..= variant
                , "publications" J..= replicate publications (1 :: Word32)
                ]
            ]
        , "permit_end" J..= J.object
            [ "task_entries" J..= entries
            , "lifetime" J..= J.object ["publication_count" J..= publications]
            ]
        ]

buildFixture :: FilePath -> FilePath -> Role -> OwnedVector -> IO Fixture
buildFixture directory receipt role vector = do
  let write name bytes = B.writeFile (directory </> name) bytes
      elfBytes = B.pack [0x7f, 0x45, 0x4c, 0x46, 1, 1, 1, 0]
      firmwareBytes = B.pack [5, 6, 7]
      nandBytes = B.pack [8, 9]
      bootRomBytes = B.pack [10, 11]
      runBytes = B.pack [12, 13]
      trajectoryBytes = B.pack [14, 15]
      firmwarePath = directory </> "firmware.bin"
      nandPath = directory </> "nand.bin"
      bootRomPath = directory </> "bootrom.bin"
      runPath = directory </> "run.json"
      trajectoryPath = directory </> "trajectory.json"
      pathsPath = directory </> "FujiModPaths.hs"
      sourceIdentityPath = directory </> "render-source-identity.json"
      sdk = "/nix/store/pfra9jndlp55cmxpjav11yskidbzg1pi-fujimod-xm1-0.1.0"
      archivePath = directory </> "bank.a"
      archiveBytes = B.pack [16, 17]
      checkerPath = directory </> "checker.bin"
      checkerBytes = B.pack [23, 24, 25]
  createDirectoryIfMissing True (receipt </> "relinked")
  write "firmware.bin" firmwareBytes
  write "nand.bin" nandBytes
  write "bootrom.bin" bootRomBytes
  write "run.json" runBytes
  write "trajectory.json" trajectoryBytes
  write "bank.a" archiveBytes
  write "checker.bin" checkerBytes
  writeFile pathsPath (unlines
    [ "module FujiModPaths (fujimodDriver, fujimodRamPushBridge, fujimodToggleBridge, fujimodRun) where"
    , "fujimodRamPushBridge = \"" ++ sdk ++ "/bin/fujimod-xm1-ram-push\""
    , "fujimodRun = \"" ++ sdk ++ "/share/fujimod-xm1/xm1-150.json\""
    ])
  let sourcePaths = renderSourceIdentityPaths ++ (if vector == RenderFrameVector then renderFrameSourceIdentityPaths else [])
      sources = [(relative, B.pack [fromIntegral index, 0]) | (index, relative) <- zip [1 :: Int ..] sourcePaths]
  forM_ sources $ \(relative, bytes) -> do
    let path = directory </> relative
    createDirectoryIfMissing True (takeDirectory path)
    B.writeFile path bytes
  BL.writeFile sourceIdentityPath (J.encode (J.object [K.fromString relative J..= digestBytes bytes | (relative, bytes) <- sources]) <> "\n")
  let session = J.object
        [ "checkpoint" J..= J.object ["directory" J..= (directory </> ("checkpoint-" ++ replicate 64 'a'))]
        , "inputs" J..= J.object
            [ "installed_dat" J..= digestBytes firmwareBytes
            , "adjustment_nand" J..= digestBytes nandBytes
            , "boot_rom" J..= digestBytes bootRomBytes
            , "run_document" J..= digestBytes runBytes
            , "model" J..= ("model" :: T.Text)
            , "procedure" J..= ("procedure" :: T.Text)
            ]
        ]
  let observationBytes = "{\"phase\":\"render-baseline\",\"trace_hits\":[]}\n" :: B.ByteString
      observationRef = J.object
        [ "phase" J..= ("render-baseline" :: T.Text), "path" J..= ("e2e-observation-0.json" :: FilePath)
        , "sha256" J..= digestBytes observationBytes, "bytes" J..= (fromIntegral (B.length observationBytes) :: Integer)
        , "trace_hits" J..= J.object
            [ "schema" J..= (1 :: Int), "path" J..= ("e2e-observation-0.json" :: FilePath)
            , "sha256" J..= digestBytes observationBytes, "count" J..= (0 :: Int) ]
        ]
      result = J.object
        [ "outcome" J..= (case role of StockRole -> "candidate-qualified"; OwnedRole -> "qualified-scoped-lifetime-diagnostic" :: T.Text)
        , "trajectory_failure" J..= (Nothing :: Maybe T.Text)
        , "forbidden_execution" J..= (Nothing :: Maybe T.Text)
        , "observations" J..= [observationRef]
        , "phases" J..= [J.object ["name" J..= ("segment render-baseline" :: T.Text)]]
        ]
  let modal = modalObservation (role == OwnedRole) vector
  let manifest = J.object ["bytes" J..= (32 :: Word32)]
  BL.writeFile (receipt </> "e2e-result.json") (J.encode result <> "\n")
  BL.writeFile (receipt </> "emulator-session.json") (J.encode session <> "\n")
  BL.writeFile (receipt </> "e2e-modal-observation.json") (J.encode modal <> "\n")
  BL.writeFile (receipt </> "e2e-modal-watch-final.json") "{}\n"
  B.writeFile (receipt </> "e2e-observation-0.json") observationBytes
  BL.writeFile (receipt </> "relinked/kernel.elf") (BL.fromStrict elfBytes)
  BL.writeFile (receipt </> "relinked/ram-push-manifest.json") (J.encode manifest <> "\n")
  BL.writeFile (receipt </> "relinked/runtime.bin") (BL.fromStrict (B.pack [18, 19]))
  trajectorySha <- digestFile trajectoryPath
  archiveSha <- digestFile archivePath
  prelinkedPath <- if role == OwnedRole then do
    let prelinked = directory </> "prelinked"
        proofVariant = vectorTag vector
        prelinkedManifest sourceIdentityBytes = J.object
          [ "base" J..= ("0x00c40000" :: T.Text)
          , "size" J..= (32 :: Word32)
          , "bank_variant" J..= proofVariant
          , "runtime_sha256" J..= digestBytes (B.pack [18, 19])
          , "source_identity" J..= J.object
              [ "rust_object_replacement_bank" J..= archiveSha
              , "render_sources_sha256" J..= digestBytes sourceIdentityBytes ]
          ]
    sourceIdentityBytes <- B.readFile sourceIdentityPath
    let manifestBytes = BL.toStrict (J.encode (prelinkedManifest sourceIdentityBytes) <> "\n")
        inputBytes = B.pack [21, 22]
        report = J.object
          [ "result" J..= ("pass" :: T.Text), "functions" J..= (1 :: Int), "instructions" J..= (1 :: Int)
          , "proven_stores" J..= (0 :: Int), "proven_branches" J..= (0 :: Int)
          , "violations" J..= ([] :: [J.Value]), "declared" J..= ([] :: [J.Value])
          , "unused_declarations" J..= ([] :: [T.Text])
          ]
        reportBytes = BL.toStrict (J.encode report <> "\n")
        proof = J.object
          [ "schema" J..= (1 :: Word32), "analysis" J..= ("bank-interface-check-r3" :: T.Text)
          , "checker_sha256" J..= digestBytes checkerBytes, "bank_variant" J..= proofVariant, "policy" J..= ("enforce" :: T.Text)
          , "manifest_sha256" J..= digestBytes manifestBytes, "runtime_sha256" J..= digestBytes (B.pack [18, 19])
          , "kernel_elf_sha256" J..= digestBytes elfBytes, "archive_sha256" J..= archiveSha
          , "allowlist_input_sha256" J..= digestBytes inputBytes, "report_sha256" J..= digestBytes reportBytes
          ]
        proofBytes = BL.toStrict (J.encode proof <> "\n")
    createDirectoryIfMissing True prelinked
    B.writeFile (prelinked </> "ram-push-manifest.json") manifestBytes
    BL.writeFile (prelinked </> "runtime.bin") (BL.fromStrict (B.pack [18, 19]))
    BL.writeFile (prelinked </> "kernel.elf") (BL.fromStrict elfBytes)
    BL.writeFile (prelinked </> "modal-scope.json") "{}\n"
    BL.writeFile (prelinked </> "bank-allowlist-input.json") (BL.fromStrict inputBytes)
    B.writeFile (prelinked </> "bank-allowlist-report.json") reportBytes
    B.writeFile (prelinked </> "bank-allowlist-proof.json") proofBytes
    B.writeFile (receipt </> "relinked/ram-push-manifest.json") manifestBytes
    B.writeFile (receipt </> "relinked/bank-allowlist.json") reportBytes
    B.writeFile (receipt </> "relinked/bank-allowlist-proof.json") proofBytes
    pure (Just prelinked)
    else pure Nothing
  let expected = Expected
        { expectedName = T.pack (takeFileName receipt)
        , expectedRole = role
        , expectedSourceCommit = "2ef924c6"
        , expectedHeadCommit = "13d92acd"
        , expectedSdk = sdk
        , expectedFujiModPaths = pathsPath
        , expectedTrajectory = trajectoryPath
        , expectedTrajectorySha = trajectorySha
        , expectedFirmware = firmwarePath
        , expectedNand = nandPath
        , expectedBootRom = bootRomPath
        , expectedRunDocument = runPath
        , expectedArchive = if role == OwnedRole then Just archivePath else Nothing
        , expectedArchiveSha = if role == OwnedRole then Just archiveSha else Nothing
        , expectedSourceIdentity = if role == OwnedRole then Just sourceIdentityPath else Nothing
        , expectedChecker = if role == OwnedRole then Just checkerPath else Nothing
        , expectedPrelinked = prelinkedPath
        , expectedPrelinkedBase = if role == OwnedRole then Just 0xc40000 else Nothing
        , expectedPrelinkedSize = if role == OwnedRole then Just 32 else Nothing
        , expectedPins = Nothing
        , expectedComposed = Nothing
        , expectedStockSession = PushedStock
        }
  pure (Fixture directory receipt expected)

priorSchemaAdmission :: Fixture -> FilePath -> IO (Either String ReceiptIdentity)
priorSchemaAdmission fixture receipt = do
  let copy = fixtureRoot fixture </> "prior-schema"
  copyTreeForTest receipt copy
  bytes <- B.readFile (copy </> "admission.json")
  B.writeFile (copy </> "admission.json") (replaceObjectField bytes "schema" (J.toJSON (1 :: Word32)))
  verifyReceipt (fixtureExpected fixture) copy

mutateAndVerify :: Fixture -> FilePath -> String -> (B.ByteString -> B.ByteString) -> IO (Either String ReceiptIdentity)
mutateAndVerify fixture receipt name change = do
  let path = receipt </> name
  bytes <- B.readFile path
  B.writeFile path (change bytes)
  verifyReceipt (fixtureExpected fixture) receipt

partialReceipt :: Fixture -> IO (Either String ReceiptIdentity)
partialReceipt fixture = do
  let copy = fixtureRoot fixture </> "partial"
  copyTreeForTest (fixtureReceipt fixture) copy
  B.writeFile (copy </> "e2e-observation-0.json") ""
  removeIfPresent (copy </> "e2e-observation-0.json")
  bindReceipt (fixtureExpected fixture) copy GuestRun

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

wrongTrajectoryDigest :: Fixture -> FilePath -> IO (Either String ReceiptIdentity)
wrongTrajectoryDigest fixture receipt = do
  wrong <- pure (parseDigest (T.replicate 64 "0"))
  case wrong of
    Left problem -> ioError (userError problem)
    Right digest -> bindReceipt ((fixtureExpected fixture) { expectedTrajectorySha = digest }) receipt GuestRun

wrongRoleReceipt :: Fixture -> FilePath -> IO (Either String ReceiptIdentity)
wrongRoleReceipt fixture receipt = do
  let expected = fixtureExpected fixture
  bindReceipt (expected { expectedRole = otherRole (expectedRole expected) }) receipt GuestRun
 where
  otherRole StockRole = OwnedRole
  otherRole OwnedRole = StockRole

badSourceIdentity :: Fixture -> String -> IO (Either String ())
badSourceIdentity fixture contents = do
  let path = fixtureRoot fixture </> "bad-source-identity.json"
  writeFile path contents
  verifyInputs ((fixtureExpected fixture) { expectedSourceIdentity = Just path })

badPrelinked :: Fixture -> (FilePath -> IO ()) -> IO (Either String ())
badPrelinked fixture mutate = case fixtureExpected fixture of
  expected | Just directory <- expectedPrelinked expected -> do
    let copy = fixtureRoot fixture </> "bad-prelinked"
    copyTreeForTest directory copy
    mutate copy
    verifyInputs expected { expectedPrelinked = Just copy }
  _ -> pure (Right ())

badPrelinkedFile :: Fixture -> FilePath -> (B.ByteString -> B.ByteString) -> IO (Either String ())
badPrelinkedFile fixture relative change = badPrelinked fixture $ \directory -> do
  let path = directory </> relative
  bytes <- B.readFile path
  B.writeFile path (change bytes)

mutateProofAnalysis :: B.ByteString -> B.ByteString
mutateProofAnalysis bytes = replaceObjectField bytes "analysis" (J.String "bank-allowlist-check-r2")

mutateProofChecker :: B.ByteString -> B.ByteString
mutateProofChecker bytes = replaceObjectField bytes "checker_sha256" (J.String (T.replicate 64 "f"))

mutateReportFailure :: B.ByteString -> B.ByteString
mutateReportFailure bytes = replaceObjectField bytes "result" (J.String "fail")

replaceObjectField :: B.ByteString -> T.Text -> J.Value -> B.ByteString
replaceObjectField bytes name value = case J.eitherDecodeStrict' bytes of
  Right (J.Object fields) -> BL.toStrict (J.encode (J.Object (KM.insert (K.fromText name) value fields)) <> "\n")
  _ -> bytes

badPrelinkedFailingReport :: Fixture -> IO (Either String ())
badPrelinkedFailingReport fixture = badPrelinked fixture $ \directory -> do
  let reportPath = directory </> "bank-allowlist-report.json"
      proofPath = directory </> "bank-allowlist-proof.json"
  reportBytes <- B.readFile reportPath
  let failing = mutateReportFailure reportBytes
  B.writeFile reportPath failing
  proofBytes <- B.readFile proofPath
  B.writeFile proofPath (replaceObjectField proofBytes "report_sha256" (J.toJSON (digestBytes failing)))

badArchive :: Fixture -> IO (Either String ())
badArchive fixture = case expectedArchive (fixtureExpected fixture) of
  Just archive -> do
    let copy = fixtureRoot fixture </> "bad-archive.a"
    bytes <- B.readFile archive
    B.writeFile copy (bytes <> B.singleton 0)
    verifyInputs ((fixtureExpected fixture) { expectedArchive = Just copy })
  Nothing -> pure (Right ())

badSourceIdentityDigest :: Fixture -> IO (Either String ())
badSourceIdentityDigest fixture = case expectedSourceIdentity (fixtureExpected fixture) of
  Just _ -> do
    let copy = fixtureRoot fixture </> "bad-source-digest.json"
        wrong = BL.toStrict (J.encode (J.object [K.fromString (fixtureRoot fixture </> "text.bin") J..= digestBytes (B.pack [0, 0])]) <> "\n")
    B.writeFile copy wrong
    verifyInputs ((fixtureExpected fixture) { expectedSourceIdentity = Just copy })
  Nothing -> pure (Right ())

observationListControl :: Fixture -> FilePath -> Maybe [J.Value] -> IO (Either String ReceiptIdentity)
observationListControl fixture receipt change = do
  let copy = fixtureRoot fixture </> ("observation-list-" ++ maybe "missing" (const "empty") change)
  copyTreeForTest receipt copy
  removeIfPresent (copy </> "admission.json")
  let path = copy </> "e2e-result.json"
  bytes <- B.readFile path
  case J.eitherDecodeStrict' bytes of
    Right (J.Object fields) -> do
      let updated = case change of
            Nothing -> KM.delete "observations" fields
            Just rows -> KM.insert "observations" (J.toJSON rows) fields
      BL.writeFile path (J.encode (J.Object updated) <> "\n")
    _ -> pure ()
  bindReceipt (fixtureExpected fixture) copy GuestRun

badSourceIdentityBytes :: Fixture -> IO (Either String ())
badSourceIdentityBytes fixture = case expectedSourceIdentity (fixtureExpected fixture) of
  Nothing -> pure (Right ())
  Just path -> do
    let copy = fixtureRoot fixture </> "unbound-source-sidecar.json"
    bytes <- B.readFile path
    B.writeFile copy (bytes <> " ")
    verifyInputs ((fixtureExpected fixture) { expectedSourceIdentity = Just copy })

mutateRenderSources :: B.ByteString -> B.ByteString
mutateRenderSources bytes = case J.eitherDecodeStrict' bytes of
  Right (J.Object fields) -> case KM.lookup "source_identity" fields of
    Just (J.Object source) -> BL.toStrict (J.encode (J.Object (KM.insert "source_identity"
      (J.Object (KM.insert "render_sources_sha256" (J.String (T.replicate 64 "f")) source)) fields)) <> "\n")
    _ -> bytes
  _ -> bytes

mutatePrelinkedManifest :: FilePath -> IO ()
mutatePrelinkedManifest directory = do
  let path = directory </> "ram-push-manifest.json"
  bytes <- B.readFile path
  case J.eitherDecodeStrict' bytes of
    Right (J.Object fields) -> BL.writeFile path (J.encode (J.Object (KM.insert "runtime_sha256" (J.String (T.replicate 64 "0")) fields)) <> "\n")
    _ -> pure ()

importSynthetic :: FilePath -> String -> Fixture -> IO Bool
importSynthetic root label fixture = do
  let directory = root </> label </> "packet"
      source = directory </> "source"
      destination = directory </> "imported"
      packetPath = directory </> "review-packet.json"
      terminalPath = directory </> "terminal.json"
  createDirectoryIfMissing True source
  copyTreeForTest (fixtureReceipt fixture) source
  BL.writeFile terminalPath "{\"passed\":true}\n"
  resultSha <- digestFile (source </> "e2e-result.json")
  sessionSha <- digestFile (source </> "emulator-session.json")
  terminalSha <- digestFile terminalPath
  let expected = fixtureExpected fixture
      packet = J.object
        [ "passed" J..= True
        , "source_commit" J..= ("2ef924c6" :: T.Text)
        , "sdk_package" J..= expectedSdk expected
        , "trajectory" J..= J.object ["path" J..= expectedTrajectory expected, "sha256" J..= expectedTrajectorySha expected]
        , "terminal" J..= J.object ["path" J..= terminalPath, "sha256" J..= terminalSha]
        , "evidence" J..= J.object
            [ "result" J..= J.object ["path" J..= (source </> "e2e-result.json"), "sha256" J..= resultSha]
            , "session" J..= J.object ["path" J..= (source </> "emulator-session.json"), "sha256" J..= sessionSha]
            ]
        ]
  BL.writeFile packetPath (J.encode packet <> "\n")
  imported <- importReceipt expected packetPath source destination
  ok <- accepts (label ++ " review-packet import admits the preserved receipt") imported
  reused <- verifyReceipt expected destination
  reusedOk <- accepts (label ++ " imported receipt reuses") reused
  before <- digestFile (source </> "e2e-result.json")
  nested <- importReceipt expected packetPath source (source </> "nested-import")
  nestedOk <- expectLeft (label ++ " nested import destination refuses") nested
  let alias = directory </> "alias-source"
  createDirectoryLink source alias
  aliased <- importReceipt expected packetPath source (alias </> "imported")
  aliasedOk <- expectLeft (label ++ " aliased import destination refuses") aliased
  createDirectoryLink (fixtureRoot fixture) (source </> "escape")
  escaped <- importReceipt expected packetPath source (directory </> "escaped-import")
  escapedOk <- expectLeft (label ++ " symlinked source tree refuses") escaped
  after <- digestFile (source </> "e2e-result.json")
  untouched <- check (label ++ " refused imports leave the source untouched") (before == after)
  pure (ok && reusedOk && nestedOk && aliasedOk && escapedOk && untouched)

-- | A composed owned role binds its DAT, bank ELF and publications, shares the stock cohort's other pins,
-- and admits only a qualified composed route of that image.
composedTests :: FilePath -> IO [Bool]
composedTests directory = do
  let receipt = directory </> "receipt"
      write name bytes = B.writeFile (directory </> name) bytes
      datBytes = B.pack [31, 32, 33]
      elfBytes = B.pack [0x7f, 0x45, 0x4c, 0x46, 1, 1, 1, 9]
      publicationsBytes = "[{\"address\":12562472,\"old\":3912060912,\"new\":3942286267}]\n" :: B.ByteString
      nandBytes = B.pack [8, 9]
      bootRomBytes = B.pack [10, 11]
      runBytes = B.pack [12, 13]
      sdk = "/nix/store/pfra9jndlp55cmxpjav11yskidbzg1pi-fujimod-xm1-0.1.0"
      session dat = J.object
        [ "checkpoint" J..= J.object ["directory" J..= (directory </> ("checkpoint-" ++ replicate 64 'b'))]
        , "inputs" J..= J.object
            [ "installed_dat" J..= digestBytes dat, "adjustment_nand" J..= digestBytes nandBytes
            , "boot_rom" J..= digestBytes bootRomBytes, "run_document" J..= digestBytes runBytes
            , "model" J..= ("model" :: T.Text), "procedure" J..= ("procedure" :: T.Text) ] ]
      observationBytes = "{\"phase\":\"render-baseline\",\"trace_hits\":[]}\n" :: B.ByteString
      observationRef = J.object
        [ "phase" J..= ("render-baseline" :: T.Text), "path" J..= ("e2e-observation-0.json" :: FilePath)
        , "sha256" J..= digestBytes observationBytes, "bytes" J..= (fromIntegral (B.length observationBytes) :: Integer)
        , "trace_hits" J..= J.object
            [ "schema" J..= (1 :: Int), "path" J..= ("e2e-observation-0.json" :: FilePath)
            , "sha256" J..= digestBytes observationBytes, "count" J..= (0 :: Int) ] ]
      result fetches reached intact = J.object
        [ "outcome" J..= ("qualified-composed-route" :: T.Text)
        , "trajectory_failure" J..= (Nothing :: Maybe T.Text)
        , "observations" J..= [observationRef]
        , "phases" J..= [J.object ["name" J..= ("segment render-baseline" :: T.Text)]]
        , "fetch_guard" J..= J.object ["forbidden_fetch_count" J..= (fetches :: Int)]
        , "halt" J..= J.object ["reached" J..= (reached :: Bool)]
        , "engine_stack" J..= J.object ["band_intact" J..= (intact :: Bool)] ]
      binding elf = J.object
        [ "dat_sha256" J..= digestBytes datBytes
        , "image" J..= J.object
            [ "elf_sha256" J..= digestBytes elf, "publications_sha256" J..= digestBytes publicationsBytes
            , "rows" J..= [J.object ["address" J..= ("0x00bfb028" :: T.Text)]] ] ]
  createDirectoryIfMissing True receipt
  write "candidate.DAT" datBytes
  write "bank.elf" elfBytes
  write "publications.json" publicationsBytes
  write "nand.bin" nandBytes
  write "bootrom.bin" bootRomBytes
  write "run.json" runBytes
  write "trajectory.json" (B.pack [14, 16])
  writeFile (directory </> "FujiModPaths.hs") (unlines
    [ "fujimodRamPushBridge = \"" ++ sdk ++ "/bin/fujimod-xm1-ram-push\""
    , "fujimodRun = \"" ++ sdk ++ "/share/fujimod-xm1/xm1-150.json\"" ])
  BL.writeFile (receipt </> "e2e-result.json") (J.encode (result 0 False True) <> "\n")
  BL.writeFile (receipt </> "emulator-session.json") (J.encode (session datBytes) <> "\n")
  BL.writeFile (receipt </> "e2e-modal-observation.json") "{}\n"
  BL.writeFile (receipt </> "e2e-execution-watch.json") "{}\n"
  BL.writeFile (receipt </> "e2e-composed-binding.json") (J.encode (binding elfBytes) <> "\n")
  B.writeFile (receipt </> "e2e-observation-0.json") observationBytes
  trajectorySha <- digestFile (directory </> "trajectory.json")
  let composed = ComposedInputs (digestBytes datBytes) (directory </> "bank.elf") (digestBytes elfBytes)
        (directory </> "publications.json") (digestBytes publicationsBytes)
      expected = Expected
        { expectedName = "composed", expectedRole = OwnedRole, expectedSourceCommit = "2ef924c6", expectedHeadCommit = "13d92acd"
        , expectedSdk = sdk, expectedFujiModPaths = directory </> "FujiModPaths.hs"
        , expectedTrajectory = directory </> "trajectory.json", expectedTrajectorySha = trajectorySha
        , expectedFirmware = directory </> "candidate.DAT", expectedNand = directory </> "nand.bin"
        , expectedBootRom = directory </> "bootrom.bin", expectedRunDocument = directory </> "run.json"
        , expectedArchive = Nothing, expectedArchiveSha = Nothing, expectedSourceIdentity = Nothing
        , expectedChecker = Nothing, expectedPrelinked = Nothing, expectedPrelinkedBase = Nothing
        , expectedPrelinkedSize = Nothing, expectedPins = Nothing, expectedComposed = Just composed, expectedStockSession = PushedStock }
      stockPins dat nand = InputPins (digestBytes dat) (digestBytes nand) (digestBytes bootRomBytes) (digestBytes runBytes)
        (ModelId "model") (ProcedureId "procedure")
      rebound name file value = do
        let copy = directory </> name
        copyTreeForTest receipt copy
        removeIfPresent (copy </> "admission.json")
        BL.writeFile (copy </> file) (J.encode value <> "\n")
        bindReceipt expected copy GuestRun
  bound <- bindReceipt expected receipt GuestRun >>= accepts "composed qualified route binds"
  reused <- verifyReceipt expected receipt >>= accepts "composed admitted receipt reuses"
  otherImage <- verifyReceipt expected { expectedComposed = Just composed { composedPublications = digestBytes "[]" } } receipt
  otherImageOk <- expectLeft "composed admission refuses another image's publications" otherImage
  cohort <- verifyInputs expected { expectedPins = Just (stockPins (B.pack [5, 6, 7]) nandBytes) }
  cohortOk <- accepts "composed role shares the stock cohort's pins but its firmware" cohort
  otherNand <- verifyInputs expected { expectedPins = Just (stockPins (B.pack [5, 6, 7]) (B.pack [1])) }
  otherNandOk <- expectLeft "composed role refuses a cohort with another NAND" otherNand
  write "altered.elf" (elfBytes <> B.singleton 0)
  alteredElf <- verifyInputs expected { expectedComposed = Just composed { composedElfPath = directory </> "altered.elf" } }
  alteredElfOk <- expectLeft "composed inputs refuse an altered ELF" alteredElf
  stockDat <- verifyInputs expected { expectedFirmware = directory </> "nand.bin" }
  stockDatOk <- expectLeft "composed inputs refuse a firmware other than the composed DAT" stockDat
  archived <- verifyInputs expected { expectedArchive = Just (directory </> "bank.elf"), expectedArchiveSha = Just (digestBytes elfBytes) }
  archivedOk <- expectLeft "composed role refuses an archive" archived
  refused <- mapM (\(label, name, file, value) -> rebound name file value >>= expectLeft label)
    [ ("composed route with a guarded fetch refuses", "fetched", "e2e-result.json", result 1 False True)
    , ("composed route that reached the halt site refuses", "halted", "e2e-result.json", result 0 True True)
    , ("composed route with a written stack band refuses", "band", "e2e-result.json", result 0 False False)
    , ("composed receipt binding another ELF refuses", "other-elf", "e2e-composed-binding.json", binding (elfBytes <> B.singleton 1))
    , ("composed receipt booting another DAT refuses", "other-dat", "emulator-session.json", session (B.pack [5, 6, 7])) ]
  pure ([bound, reused, otherImageOk, cohortOk, otherNandOk, alteredElfOk, stockDatOk, archivedOk] ++ refused)

-- | The stock role's fresh-boot no-push receipt of the stock DAT, and the receipts of other kinds it must not admit.
noPushTests :: FilePath -> IO [Bool]
noPushTests directory = do
  let receipt = directory </> "receipt"
      write name bytes = B.writeFile (directory </> name) bytes
      datBytes = B.pack [41, 42, 43]
      nandBytes = B.pack [8, 9]
      bootRomBytes = B.pack [10, 11]
      runBytes = B.pack [12, 13]
      sdk = "/nix/store/pfra9jndlp55cmxpjav11yskidbzg1pi-fujimod-xm1-0.1.0"
      session dat = J.object
        [ "checkpoint" J..= J.object ["directory" J..= (directory </> ("checkpoint-" ++ replicate 64 'c'))]
        , "inputs" J..= J.object
            [ "installed_dat" J..= digestBytes dat, "adjustment_nand" J..= digestBytes nandBytes
            , "boot_rom" J..= digestBytes bootRomBytes, "run_document" J..= digestBytes runBytes
            , "model" J..= ("model" :: T.Text), "procedure" J..= ("procedure" :: T.Text) ] ]
      observationBytes = "{\"phase\":\"render-baseline\",\"trace_hits\":[]}\n" :: B.ByteString
      observationRef = J.object
        [ "phase" J..= ("render-baseline" :: T.Text), "path" J..= ("e2e-observation-0.json" :: FilePath)
        , "sha256" J..= digestBytes observationBytes, "bytes" J..= (fromIntegral (B.length observationBytes) :: Integer)
        , "trace_hits" J..= J.object
            [ "schema" J..= (1 :: Int), "path" J..= ("e2e-observation-0.json" :: FilePath)
            , "sha256" J..= digestBytes observationBytes, "count" J..= (0 :: Int) ] ]
      route = [ "trajectory_failure" J..= (Nothing :: Maybe T.Text), "observations" J..= [observationRef]
              , "phases" J..= [J.object ["name" J..= ("segment render-baseline" :: T.Text)]] ]
      noPushResult outcome = J.object (["session" J..= ("fresh-boot-no-push" :: T.Text), "outcome" J..= (outcome :: T.Text)] ++ route)
      pushedResult = J.object (["outcome" J..= ("candidate-qualified" :: T.Text)] ++ route)
      composedResult = J.object (route ++
        [ "outcome" J..= ("qualified-composed-route" :: T.Text)
        , "fetch_guard" J..= J.object ["forbidden_fetch_count" J..= (0 :: Int)]
        , "halt" J..= J.object ["reached" J..= False]
        , "engine_stack" J..= J.object ["band_intact" J..= True] ])
  createDirectoryIfMissing True receipt
  write "FWUP0002.DAT" datBytes
  write "candidate.DAT" (B.pack [31, 32, 33])
  write "nand.bin" nandBytes
  write "bootrom.bin" bootRomBytes
  write "run.json" runBytes
  write "trajectory.json" (B.pack [14, 17])
  writeFile (directory </> "FujiModPaths.hs") (unlines
    [ "fujimodRamPushBridge = \"" ++ sdk ++ "/bin/fujimod-xm1-ram-push\""
    , "fujimodRun = \"" ++ sdk ++ "/share/fujimod-xm1/xm1-150.json\"" ])
  BL.writeFile (receipt </> "e2e-result.json") (J.encode (noPushResult "qualified-stock-route") <> "\n")
  BL.writeFile (receipt </> "emulator-session.json") (J.encode (session datBytes) <> "\n")
  BL.writeFile (receipt </> "e2e-modal-observation.json") "{}\n"
  BL.writeFile (receipt </> "e2e-execution-watch.json") "{}\n"
  B.writeFile (receipt </> "e2e-observation-0.json") observationBytes
  trajectorySha <- digestFile (directory </> "trajectory.json")
  let stockDat = digestBytes datBytes
      expected = Expected
        { expectedName = "no-push", expectedRole = StockRole, expectedSourceCommit = "2ef924c6", expectedHeadCommit = "13d92acd"
        , expectedSdk = sdk, expectedFujiModPaths = directory </> "FujiModPaths.hs"
        , expectedTrajectory = directory </> "trajectory.json", expectedTrajectorySha = trajectorySha
        , expectedFirmware = directory </> "FWUP0002.DAT", expectedNand = directory </> "nand.bin"
        , expectedBootRom = directory </> "bootrom.bin", expectedRunDocument = directory </> "run.json"
        , expectedArchive = Nothing, expectedArchiveSha = Nothing, expectedSourceIdentity = Nothing
        , expectedChecker = Nothing, expectedPrelinked = Nothing, expectedPrelinkedBase = Nothing
        , expectedPrelinkedSize = Nothing, expectedPins = Nothing, expectedComposed = Nothing
        , expectedStockSession = NoPushStock stockDat }
      rebound name files = do
        let copy = directory </> name
        copyTreeForTest receipt copy
        removeIfPresent (copy </> "admission.json")
        forM_ files $ \(file, value) -> BL.writeFile (copy </> file) (J.encode value <> "\n")
        bindReceipt expected copy GuestRun
  bound <- bindReceipt expected receipt GuestRun >>= accepts "no-push stock route of the stock DAT binds"
  reused <- verifyReceipt expected receipt >>= accepts "no-push admitted receipt reuses"
  pushedReuse <- verifyReceipt expected { expectedStockSession = PushedStock } receipt
  pushedReuseOk <- expectLeft "a no-push admission does not admit a pushed stock role" pushedReuse
  otherDat <- verifyInputs expected { expectedFirmware = directory </> "candidate.DAT" }
  otherDatOk <- expectLeft "no-push inputs refuse a firmware other than the stock DAT" otherDat
  owned <- verifyInputs expected { expectedRole = OwnedRole }
  ownedOk <- expectLeft "an owned role refuses the no-push session" owned
  refused <- mapM (\(label, name, files) -> rebound name files >>= expectLeft label)
    [ ("a pushed stock receipt passed as the no-push stock role refuses", "pushed", [("e2e-result.json", pushedResult)])
    , ( "a composed receipt passed as the no-push stock role refuses", "composed"
      , [ ("e2e-result.json", composedResult)
        , ("e2e-composed-binding.json", J.object ["dat_sha256" J..= stockDat, "image" J..= J.object []]) ] )
    , ("a failed no-push route refuses", "failed", [("e2e-result.json", noPushResult "failed-stock-route")])
    , ("a no-push receipt booting another DAT refuses", "other-dat", [("emulator-session.json", session (B.pack [31, 32, 33]))]) ]
  pure ([bound, reused, pushedReuseOk, otherDatOk, ownedOk] ++ refused)
