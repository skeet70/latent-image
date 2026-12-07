{-# LANGUAGE GHC2021 #-}
{-# LANGUAGE OverloadedStrings #-}

-- | Host admission for one completed render-pair receipt and for the inputs of a role that has
-- not run yet. A receipt is admitted only against the exact inputs it names.
module Emulation.RenderPairAdmission
  ( Role (..)
  , roleText
  , Digest
  , digestText
  , digestBytes
  , digestFile
  , parseDigest
  , CommitId (..)
  , commitText
  , ModelId (..)
  , ProcedureId (..)
  , CheckpointId (..)
  , checkpointText
  , Expected (..)
  , expectedRole
  , Boot (..)
  , ComposedInputs (..)
  , InputPins (..)
  , ReceiptIdentity (..)
  , ReceiptArtifacts (..)
  , verifyInputs
  , verifyReceipt
  , bindReceipt
  ) where

import Control.Applicative ((<|>))
import Control.Monad (forM, unless)
import qualified Data.Aeson as J
import qualified Data.Aeson.Key as K
import qualified Data.Aeson.Types as J
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as BL
import Data.Char (isDigit)
import Data.List (isInfixOf, nub, sort, stripPrefix)
import Data.String (IsString (..))
import qualified Data.Text as T
import Data.Word (Word32)
import Emulation.Sha256 (Sha256, parseSha256Hex, sha256, sha256File, sha256Hex)
import Emulation.NoPushSession (checkNoPushResult, noPushSessionKind)
import qualified Emulation.ObservationStream as OS
import System.Directory (doesFileExist, listDirectory, removeFile, renameFile)
import System.FilePath ((</>), takeFileName)
import System.IO.Error (catchIOError, isDoesNotExistError)

data Role = StockRole | OwnedRole deriving (Eq, Show)

roleText :: Role -> T.Text
roleText StockRole = "stock"
roleText OwnedRole = "owned"

parseRole :: T.Text -> Either String Role
parseRole "stock" = Right StockRole
parseRole "owned" = Right OwnedRole
parseRole other = Left ("unknown render role " ++ T.unpack other)

newtype Digest = Digest Sha256

instance Eq Digest where
  Digest left == Digest right = left == right

instance Ord Digest where
  compare (Digest left) (Digest right) = compare (sha256Hex left) (sha256Hex right)

instance Show Digest where
  show (Digest sha) = sha256Hex sha

digestText :: Digest -> T.Text
digestText (Digest sha) = T.pack (sha256Hex sha)

parseDigest :: T.Text -> Either String Digest
parseDigest text = Digest <$> parseSha256Hex (T.unpack text)

digestFile :: FilePath -> IO Digest
digestFile path = Digest <$> sha256File path

digestBytes :: B.ByteString -> Digest
digestBytes = Digest . sha256

newtype CommitId = CommitId T.Text deriving (Eq, Ord, Show)

commitText :: CommitId -> T.Text
commitText (CommitId text) = text

instance IsString CommitId where
  fromString = CommitId . T.pack

newtype ModelId = ModelId T.Text deriving (Eq, Ord, Show)

newtype ProcedureId = ProcedureId T.Text deriving (Eq, Ord, Show)

newtype CheckpointId = CheckpointId T.Text deriving (Eq, Ord, Show)

checkpointText :: CheckpointId -> T.Text
checkpointText (CheckpointId text) = text

-- | The input identities one role's invocation must use. 'expectedPins' carries the guest inputs
-- a previously admitted role of the same cohort recorded, so both roles bind the same inputs.
data Expected = Expected
  { expectedName :: T.Text
  , expectedSourceCommit :: CommitId
  , expectedHeadCommit :: CommitId
  , expectedSdk :: FilePath
  , expectedFujiModPaths :: FilePath
  , expectedTrajectory :: FilePath
  , expectedTrajectorySha :: Digest
  , expectedFirmware :: FilePath
  , expectedNand :: FilePath
  , expectedBootRom :: FilePath
  , expectedRunDocument :: FilePath
  , expectedPins :: Maybe InputPins
  , expectedBoot :: Boot
  }

-- | What a role fresh-boots: the stock role the stock DAT of this digest alone, with no push; the owned
-- role a composed fixed image.
data Boot = NoPushStock Digest | ComposedImage ComposedInputs deriving (Eq, Show)

expectedRole :: Expected -> Role
expectedRole expected = case expectedBoot expected of
  NoPushStock _ -> StockRole
  ComposedImage _ -> OwnedRole

data InputPins = InputPins
  { pinsInstalledDat :: Digest
  , pinsAdjustmentNand :: Digest
  , pinsBootRom :: Digest
  , pinsRunDocument :: Digest
  , pinsModel :: ModelId
  , pinsProcedure :: ProcedureId
  } deriving (Eq, Show)

-- | A composed fixed image: the DAT the role boots, its bank ELF and its staged publications.
data ComposedInputs = ComposedInputs
  { composedDat :: Digest
  , composedElfPath :: FilePath
  , composedElf :: Digest
  , composedPublicationsPath :: FilePath
  , composedPublications :: Digest
  } deriving (Eq, Show)

-- | The receipt files a role's identity binds beside its result, session and modal observation.
data ReceiptArtifacts
  = ComposedArtifacts { artifactFetchGuard :: Digest, artifactBinding :: Digest }
  | NoPushArtifacts { artifactExecutionWatch :: Digest }
  deriving (Eq, Show)

-- | What a verified receipt records. Every digest is recomputed at verification time.
data ReceiptIdentity = ReceiptIdentity
  { identityName :: T.Text
  , identityRole :: Role
  , identityPhases :: [T.Text]
  , identityObservationCount :: Int
  , identityPins :: InputPins
  , identityCheckpoint :: CheckpointId
  , identityKernelElf :: Digest
  , identityResult :: Digest
  , identitySession :: Digest
  , identityModal :: Digest
  , identityArtifacts :: ReceiptArtifacts
  } deriving (Eq, Show)

-- JSON ---------------------------------------------------------------------------------------

instance J.FromJSON Digest where
  parseJSON = J.withText "SHA-256" (either fail pure . parseDigest)

instance J.ToJSON Digest where
  toJSON = J.String . digestText

instance J.FromJSON CommitId where
  parseJSON = J.withText "commit" (pure . CommitId)

instance J.ToJSON CommitId where
  toJSON = J.String . commitText

instance J.FromJSON ModelId where
  parseJSON = J.withText "model" (pure . ModelId)

instance J.ToJSON ModelId where
  toJSON (ModelId text) = J.String text

instance J.FromJSON ProcedureId where
  parseJSON = J.withText "procedure" (pure . ProcedureId)

instance J.ToJSON ProcedureId where
  toJSON (ProcedureId text) = J.String text

instance J.FromJSON CheckpointId where
  parseJSON = J.withText "checkpoint" (pure . CheckpointId)

instance J.ToJSON CheckpointId where
  toJSON = J.String . checkpointText

instance J.FromJSON Role where
  parseJSON = J.withText "render role" (either fail pure . parseRole)

instance J.ToJSON Role where
  toJSON = J.String . roleText

-- Input verification -------------------------------------------------------------------------

-- | Runs before any guest launch.
verifyInputs :: Expected -> IO (Either String ())
verifyInputs expected = runChecks
  [ checkDigest "trajectory" (expectedTrajectory expected) (expectedTrajectorySha expected)
  , checkFujiModPaths expected
  , checkBoot expected
  , checkPins expected
  ]

runChecks :: [IO (Either String ())] -> IO (Either String ())
runChecks checks = do
  results <- sequence checks
  pure (case [problem | Left problem <- results] of [] -> Right (); problem : _ -> Left problem)

checkDigest :: String -> FilePath -> Digest -> IO (Either String ())
checkDigest label path expected = do
  present <- doesFileExist path
  if not present then pure (Left ("missing " ++ label ++ ": " ++ path)) else do
    actual <- digestFile path
    pure (if actual == expected then Right () else Left
      (label ++ " SHA-256 " ++ T.unpack (digestText actual) ++ " differs from " ++ T.unpack (digestText expected)))

checkFujiModPaths :: Expected -> IO (Either String ())
checkFujiModPaths expected = do
  present <- doesFileExist (expectedFujiModPaths expected)
  if not present then pure (Left ("missing generated FujiModPaths: " ++ expectedFujiModPaths expected)) else do
    text <- readFile (expectedFujiModPaths expected)
    let sdk = expectedSdk expected
        wanted =
          [ "fujimodRamPushBridge = \"" ++ sdk ++ "/bin/fujimod-xm1-ram-push\""
          , "fujimodRun = \"" ++ sdk ++ "/share/fujimod-xm1/xm1-150.json\""
          ]
    pure (if all (`isInfixOf` text) wanted then Right () else Left
      ("built viewer does not name SDK " ++ sdk ++ " for its bridge and run document"))

checkBoot :: Expected -> IO (Either String ())
checkBoot expected = case expectedBoot expected of
  NoPushStock dat -> checkDigest "stock DAT" (expectedFirmware expected) dat
  ComposedImage composed -> runChecks
    [ checkDigest "composed DAT" (expectedFirmware expected) (composedDat composed)
    , checkDigest "composed ELF" (composedElfPath composed) (composedElf composed)
    , checkDigest "composed publications" (composedPublicationsPath composed) (composedPublications composed) ]

-- | Which of a cohort's pins a role shares: a composed role boots its own DAT.
data PinScope = AllPins | PinsButFirmware

-- | The cohort's pins from the stock role's admission.
checkPins :: Expected -> IO (Either String ())
checkPins expected = case expectedPins expected of
  Nothing -> pure (Right ())
  Just pins -> runChecks (pinChecks scope expected pins)
 where
  scope = case expectedBoot expected of
    NoPushStock _ -> AllPins
    ComposedImage _ -> PinsButFirmware

pinChecks :: PinScope -> Expected -> InputPins -> [IO (Either String ())]
pinChecks scope expected pins =
  [ checkDigest "firmware" (expectedFirmware expected) (pinsInstalledDat pins) | AllPins <- [scope] ]
  ++ [ checkDigest "NAND" (expectedNand expected) (pinsAdjustmentNand pins)
     , checkDigest "boot ROM" (expectedBootRom expected) (pinsBootRom pins)
     , checkDigest "run document" (expectedRunDocument expected) (pinsRunDocument pins)
     ]

-- Receipt verification -----------------------------------------------------------------------

-- | Re-verifies an admitted receipt. It refuses when the admission is missing, when any bound
-- file changed, or when the receipt no longer has the admitted role's shape.
verifyReceipt :: Expected -> FilePath -> IO (Either String ReceiptIdentity)
verifyReceipt expected directory = do
  inputs <- verifyInputs expected
  case inputs of
    Left problem -> pure (Left problem)
    Right () -> do
      admission <- readAdmission directory
      case admission of
        Left problem -> pure (Left problem)
        Right value -> case J.fromJSON value of
          J.Error problem -> pure (Left ("admission record: " ++ problem))
          J.Success (record :: AdmissionRecord) -> case admissionMismatch expected record of
            Just problem -> pure (Left problem)
            Nothing -> do
              pins <- runChecks (pinChecks AllPins expected (recordPins record))
              case pins of
                Left problem -> pure (Left problem)
                Right () -> do
                  contents <- verifyContents expected directory
                  pure $ case contents of
                    Left problem -> Left problem
                    Right identity -> case receiptMismatch record identity of
                      Just problem -> Left problem
                      Nothing -> Right identity

-- | Verifies a guest run's receipt that has no admission record yet and writes one.
bindReceipt :: Expected -> FilePath -> IO (Either String ReceiptIdentity)
bindReceipt expected directory = do
  inputs <- verifyInputs expected
  case inputs of
    Left problem -> pure (Left problem)
    Right () -> do
      contents <- verifyContents expected directory
      case contents of
        Left problem -> pure (Left problem)
        Right identity -> do
          let record = admissionRecord expected identity
          exists <- doesFileExist (directory </> "admission.json")
          if exists
            then pure (Left "receipt already has an admission record; verify it instead")
            else do
              writeAtomic (directory </> "admission.json") (BL.toStrict (J.encode record) <> "\n")
              pure (Right identity)

-- Admission record ---------------------------------------------------------------------------

data AdmissionRecord = AdmissionRecord
  { recordName :: T.Text
  , recordRole :: Role
  , recordSourceCommit :: CommitId
  , recordHeadCommit :: CommitId
  , recordSdk :: FilePath
  , recordTrajectory :: FilePath
  , recordTrajectorySha :: Digest
  , recordBoot :: Boot
  , recordPins :: InputPins
  , recordCheckpoint :: CheckpointId
  , recordKernelElf :: Digest
  , recordResult :: Digest
  , recordSession :: Digest
  , recordModal :: Digest
  , recordArtifacts :: ReceiptArtifacts
  , recordPhases :: [T.Text]
  , recordObservationCount :: Int
  }

admissionSchema :: Word32
admissionSchema = 3

admissionContract :: T.Text
admissionContract = "render-pair-receipt-admission"

instance J.ToJSON AdmissionRecord where
  toJSON record = J.object
    [ "schema" J..= admissionSchema
    , "contract" J..= admissionContract
    , "name" J..= recordName record
    , "role" J..= roleText (recordRole record)
    , "source_commit" J..= recordSourceCommit record
    , "head_commit" J..= recordHeadCommit record
    , "sdk_package" J..= recordSdk record
    , "trajectory" J..= J.object ["path" J..= recordTrajectory record, "sha256" J..= recordTrajectorySha record]
    , "boot" J..= bootValue (recordBoot record)
    , "inputs" J..= pinsValue (recordPins record)
    , "checkpoint" J..= recordCheckpoint record
    , "receipt" J..= J.object (
        [ "kernel_elf_sha256" J..= recordKernelElf record
        , "e2e_result_sha256" J..= recordResult record
        , "emulator_session_sha256" J..= recordSession record
        , "e2e_modal_observation_sha256" J..= recordModal record
        , "phases" J..= recordPhases record
        , "observation_count" J..= recordObservationCount record
        ] ++ artifactFields (recordArtifacts record))
    ]

instance J.FromJSON AdmissionRecord where
  parseJSON = J.withObject "admission record" $ \fields -> do
    schema <- fields J..: "schema"
    unless (schema == admissionSchema) (fail "unsupported admission record version")
    contract <- fields J..: "contract"
    unless (contract == admissionContract) (fail "not a render pair admission record")
    receipt <- fields J..: "receipt"
    trajectory <- fields J..: "trajectory"
    artifacts <- J.withObject "receipt" (\r ->
      (ComposedArtifacts <$> r J..: "e2e_execution_watch_sha256" <*> r J..: "e2e_composed_binding_sha256")
      <|> (NoPushArtifacts <$> r J..: "e2e_execution_watch_sha256")) receipt
    AdmissionRecord
      <$> fields J..: "name" <*> fields J..: "role" <*> fields J..: "source_commit" <*> fields J..: "head_commit"
      <*> fields J..: "sdk_package"
      <*> J.withObject "trajectory" (\t -> t J..: "path") trajectory
      <*> J.withObject "trajectory" (\t -> t J..: "sha256") trajectory
      <*> (fields J..: "boot" >>= parseBoot)
      <*> fields J..: "inputs"
      <*> fields J..: "checkpoint"
      <*> J.withObject "receipt" (\r -> r J..: "kernel_elf_sha256") receipt
      <*> J.withObject "receipt" (\r -> r J..: "e2e_result_sha256") receipt
      <*> J.withObject "receipt" (\r -> r J..: "emulator_session_sha256") receipt
      <*> J.withObject "receipt" (\r -> r J..: "e2e_modal_observation_sha256") receipt
      <*> pure artifacts
      <*> J.withObject "receipt" (\r -> r J..: "phases") receipt
      <*> J.withObject "receipt" (\r -> r J..: "observation_count") receipt

pinsValue :: InputPins -> J.Value
pinsValue pins = J.object
  [ "installed_dat" J..= pinsInstalledDat pins
  , "adjustment_nand" J..= pinsAdjustmentNand pins
  , "boot_rom" J..= pinsBootRom pins
  , "run_document" J..= pinsRunDocument pins
  , "model" J..= pinsModel pins
  , "procedure" J..= pinsProcedure pins
  ]

instance J.FromJSON InputPins where
  parseJSON = J.withObject "admission inputs" $ \fields ->
    InputPins <$> fields J..: "installed_dat" <*> fields J..: "adjustment_nand" <*> fields J..: "boot_rom"
      <*> fields J..: "run_document" <*> fields J..: "model" <*> fields J..: "procedure"

bootValue :: Boot -> J.Value
bootValue (NoPushStock dat) = J.object ["kind" J..= noPushSessionKind, "dat_sha256" J..= dat]
bootValue (ComposedImage composed) = J.object
  [ "kind" J..= composedBootKind
  , "dat_sha256" J..= composedDat composed
  , "elf" J..= J.object ["path" J..= composedElfPath composed, "sha256" J..= composedElf composed]
  , "publications" J..= J.object ["path" J..= composedPublicationsPath composed, "sha256" J..= composedPublications composed] ]

composedBootKind :: T.Text
composedBootKind = "fresh-boot-composed"

parseBoot :: J.Value -> J.Parser Boot
parseBoot = J.withObject "boot" $ \fields -> do
  kind <- fields J..: "kind"
  if kind == noPushSessionKind then NoPushStock <$> fields J..: "dat_sha256"
  else if kind == composedBootKind then do
    elf <- fields J..: "elf"
    publications <- fields J..: "publications"
    fmap ComposedImage $ ComposedInputs <$> fields J..: "dat_sha256"
      <*> J.withObject "composed ELF" (J..: "path") elf <*> J.withObject "composed ELF" (J..: "sha256") elf
      <*> J.withObject "composed publications" (J..: "path") publications
      <*> J.withObject "composed publications" (J..: "sha256") publications
  else fail "unknown boot"

artifactFields :: ReceiptArtifacts -> [(K.Key, J.Value)]
artifactFields artifacts = case artifacts of
  ComposedArtifacts guard binding ->
    [ "e2e_execution_watch_sha256" J..= guard, "e2e_composed_binding_sha256" J..= binding ]
  NoPushArtifacts watch -> [ "e2e_execution_watch_sha256" J..= watch ]

admissionRecord :: Expected -> ReceiptIdentity -> AdmissionRecord
admissionRecord expected identity = AdmissionRecord
  { recordName = expectedName expected
  , recordRole = expectedRole expected
  , recordSourceCommit = expectedSourceCommit expected
  , recordHeadCommit = expectedHeadCommit expected
  , recordSdk = expectedSdk expected
  , recordTrajectory = expectedTrajectory expected
  , recordTrajectorySha = expectedTrajectorySha expected
  , recordBoot = expectedBoot expected
  , recordPins = identityPins identity
  , recordCheckpoint = identityCheckpoint identity
  , recordKernelElf = identityKernelElf identity
  , recordResult = identityResult identity
  , recordSession = identitySession identity
  , recordModal = identityModal identity
  , recordArtifacts = identityArtifacts identity
  , recordPhases = identityPhases identity
  , recordObservationCount = identityObservationCount identity
  }

admissionMismatch :: Expected -> AdmissionRecord -> Maybe String
admissionMismatch expected record
  | recordName record /= expectedName expected = Just "admission names a different case"
  | recordRole record /= expectedRole expected = Just "admission names a different role"
  | not (commitMatches (recordSourceCommit record) (expectedSourceCommit expected)) = Just "admission names a different source commit"
  | recordSdk record /= expectedSdk expected = Just "admission names a different SDK package"
  | recordTrajectorySha record /= expectedTrajectorySha expected = Just "admission names a different trajectory"
  | recordBoot record /= expectedBoot expected = Just "admission names a different boot image"
  | otherwise = Nothing
 where
  commitMatches (CommitId recorded) (CommitId wanted) = recorded == wanted
    || (T.length recorded >= 8 && recorded `T.isPrefixOf` wanted)
    || (T.length wanted >= 8 && wanted `T.isPrefixOf` recorded)

receiptMismatch :: AdmissionRecord -> ReceiptIdentity -> Maybe String
receiptMismatch record identity
  | recordPins record /= identityPins identity = Just "receipt guest inputs differ from the admission"
  | recordCheckpoint record /= identityCheckpoint identity = Just "receipt checkpoint differs from the admission"
  | recordKernelElf record /= identityKernelElf identity = Just "receipt kernel ELF differs from the admission"
  | recordResult record /= identityResult identity = Just "receipt result differs from the admission"
  | recordSession record /= identitySession identity = Just "receipt session differs from the admission"
  | recordModal record /= identityModal identity = Just "receipt modal observation differs from the admission"
  | recordArtifacts record /= identityArtifacts identity = Just "receipt composed binding or execution watch differs from the admission"
  | recordPhases record /= identityPhases identity = Just "receipt phases differ from the admission"
  | recordObservationCount record /= identityObservationCount identity = Just "receipt observation count differs from the admission"
  | otherwise = Nothing

readAdmission :: FilePath -> IO (Either String J.Value)
readAdmission directory = do
  present <- doesFileExist (directory </> "admission.json")
  if not present then pure (Left ("no admission record in " ++ directory ++ "; a nonempty receipt is not reusable without one"))
    else jsonFile (directory </> "admission.json")

jsonFile :: FilePath -> IO (Either String J.Value)
jsonFile path = do
  bytes <- B.readFile path
  pure (J.eitherDecodeStrict' bytes)

-- Receipt contents ---------------------------------------------------------------------------

verifyContents :: Expected -> FilePath -> IO (Either String ReceiptIdentity)
verifyContents expected directory = case expectedBoot expected of
  ComposedImage composed -> verifyComposedContents expected composed directory
  NoPushStock dat -> verifyNoPushContents expected dat directory

requireFiles :: FilePath -> [FilePath] -> IO (Either String ())
requireFiles directory names = do
  missing <- fmap concat $ forM names $ \name -> do
    file <- doesFileExist (directory </> name)
    pure [name | not file]
  pure (case missing of
    name : _ -> Left ("receipt is partial; missing " ++ name)
    [] -> Right ())

-- | The result's observation references against the receipt's numbered documents.
checkObservationDocuments :: FilePath -> J.Value -> [Int] -> IO (Either String ())
checkObservationDocuments directory result indices = do
  bound <- OS.loadReceiptObservationValues directory result
  pure $ case bound of
    Left problem -> Left problem
    Right verified
      | map (takeFileName . fst) verified /= ["e2e-observation-" ++ show index ++ ".json" | index <- indices] ->
          Left "observation references do not match the receipt's numbered documents"
      | otherwise -> Right ()

verifyComposedContents :: Expected -> ComposedInputs -> FilePath -> IO (Either String ReceiptIdentity)
verifyComposedContents expected composed directory = do
  present <- requireFiles directory
    [ "e2e-result.json", "emulator-session.json", "e2e-modal-observation.json"
    , "e2e-execution-watch.json", "e2e-composed-binding.json" ]
  case present of
    Left problem -> pure (Left problem)
    Right () -> do
      resultValue <- jsonFile (directory </> "e2e-result.json")
      sessionValue <- jsonFile (directory </> "emulator-session.json")
      bindingValue <- jsonFile (directory </> "e2e-composed-binding.json")
      observations <- observationFiles directory
      case (resultValue, sessionValue, bindingValue, observations) of
        (Left problem, _, _, _) -> pure (Left problem)
        (_, Left problem, _, _) -> pure (Left problem)
        (_, _, Left problem, _) -> pure (Left ("composed binding: " ++ problem))
        (_, _, _, Left problem) -> pure (Left problem)
        (Right result, Right session, Right binding, Right indices) ->
          case decodeComposedReceipt expected composed result session binding indices of
            Left problem -> pure (Left problem)
            Right identity -> do
              documents <- checkObservationDocuments directory result indices
              [resultSha, sessionSha, modalSha, guardSha, bindingSha] <- mapM (digestFile . (directory </>))
                ["e2e-result.json", "emulator-session.json", "e2e-modal-observation.json", "e2e-execution-watch.json", "e2e-composed-binding.json"]
              pure $ do
                documents
                pure identity
                  { identityResult = resultSha
                  , identitySession = sessionSha
                  , identityModal = modalSha
                  , identityArtifacts = ComposedArtifacts guardSha bindingSha
                  }

verifyNoPushContents :: Expected -> Digest -> FilePath -> IO (Either String ReceiptIdentity)
verifyNoPushContents expected dat directory = do
  present <- requireFiles directory
    ["e2e-result.json", "emulator-session.json", "e2e-modal-observation.json", "e2e-execution-watch.json"]
  case present of
    Left problem -> pure (Left problem)
    Right () -> do
      resultValue <- jsonFile (directory </> "e2e-result.json")
      sessionValue <- jsonFile (directory </> "emulator-session.json")
      observations <- observationFiles directory
      case (resultValue, sessionValue, observations) of
        (Left problem, _, _) -> pure (Left problem)
        (_, Left problem, _) -> pure (Left problem)
        (_, _, Left problem) -> pure (Left problem)
        (Right result, Right session, Right indices) ->
          case decodeNoPushReceipt expected dat result session indices of
            Left problem -> pure (Left problem)
            Right identity -> do
              documents <- checkObservationDocuments directory result indices
              [resultSha, sessionSha, modalSha, watchSha] <- mapM (digestFile . (directory </>))
                ["e2e-result.json", "emulator-session.json", "e2e-modal-observation.json", "e2e-execution-watch.json"]
              pure $ do
                documents
                pure identity
                  { identityResult = resultSha
                  , identitySession = sessionSha
                  , identityModal = modalSha
                  , identityArtifacts = NoPushArtifacts watchSha
                  }

observationFiles :: FilePath -> IO (Either String [Int])
observationFiles directory = do
  names <- listDirectory directory
  let indices = [read digits :: Int
                | name <- names
                , Just rest <- [stripPrefix "e2e-observation-" name]
                , let digits = takeWhile isDigit rest
                , not (null digits)
                , drop (length digits) rest == ".json"]
      ordered = sort indices
  pure (if ordered == [0 .. length ordered - 1] && not (null ordered)
    then Right ordered
    else Left ("observation files are not one per segment: " ++ show ordered))

-- | An identity whose file digests 'verifyComposedContents' and 'verifyNoPushContents' fill in.
routeReceipt :: Expected -> [T.Text] -> Int -> InputPins -> CheckpointId -> Digest -> ReceiptArtifacts -> ReceiptIdentity
routeReceipt expected segments observations pins checkpoint kernel artifacts = ReceiptIdentity
  { identityName = expectedName expected
  , identityRole = expectedRole expected
  , identityPhases = segments
  , identityObservationCount = observations
  , identityPins = pins
  , identityCheckpoint = checkpoint
  , identityKernelElf = kernel
  , identityResult = digestBytes B.empty
  , identitySession = digestBytes B.empty
  , identityModal = digestBytes B.empty
  , identityArtifacts = artifacts
  }

-- | A composed route's receipt: the qualified outcome with no guarded fetch, no halt and an intact engine
-- stack band, the session's boot of the composed DAT, and the binding of the admitted ELF and publications.
decodeComposedReceipt :: Expected -> ComposedInputs -> J.Value -> J.Value -> J.Value -> [Int] -> Either String ReceiptIdentity
decodeComposedReceipt expected composed result session binding indices =
  J.parseEither (\_ -> do
    (outcome, trajectoryFailure, fetches, halted, bandIntact) <- J.withObject "e2e result" (\fields -> (,,,,)
      <$> (fields J..: "outcome" :: J.Parser T.Text)
      <*> (fields J..:? "trajectory_failure" :: J.Parser (Maybe J.Value))
      <*> (fields J..: "fetch_guard" >>= J.withObject "fetch guard" (J..: "forbidden_fetch_count") :: J.Parser Int)
      <*> (fields J..: "halt" >>= J.withObject "halt" (J..: "reached") :: J.Parser Bool)
      <*> (fields J..: "engine_stack" >>= J.withObject "engine stack" (J..: "band_intact") :: J.Parser Bool)) result
    unless (outcome == "qualified-composed-route" && trajectoryFailure == Nothing && fetches == 0 && not halted && bandIntact)
      (fail "receipt is not a qualified composed route")
    (segments, checkpoint, pins) <- routeIdentity result session indices
    unless (pinsInstalledDat pins == composedDat composed) (fail "receipt booted a DAT other than the composed image")
    (dat, elf, publications) <- J.withObject "composed binding" (\fields -> do
      image <- fields J..: "image"
      (,,) <$> fields J..: "dat_sha256"
        <*> J.withObject "composed image" (J..: "elf_sha256") image
        <*> J.withObject "composed image" (J..: "publications_sha256") image) binding
    unless (dat == composedDat composed && elf == composedElf composed && publications == composedPublications composed)
      (fail "receipt binds a composed image other than the admitted one")
    pure (routeReceipt expected segments (length indices) pins checkpoint (composedElf composed)
      (ComposedArtifacts (digestBytes B.empty) (digestBytes B.empty)))) J.Null

-- | A no-push route's receipt: a qualified fresh-boot no-push result and the session's boot of the stock DAT.
decodeNoPushReceipt :: Expected -> Digest -> J.Value -> J.Value -> [Int] -> Either String ReceiptIdentity
decodeNoPushReceipt expected dat result session indices = do
  checkNoPushResult result
  J.parseEither (\_ -> do
    (segments, checkpoint, pins) <- routeIdentity result session indices
    unless (pinsInstalledDat pins == dat) (fail "receipt booted a DAT other than the stock DAT")
    pure (routeReceipt expected segments (length indices) pins checkpoint dat (NoPushArtifacts (digestBytes B.empty)))) J.Null

-- | The segments a result's phases name, one per observation file, and its session's checkpoint and guest inputs.
routeIdentity :: J.Value -> J.Value -> [Int] -> J.Parser ([T.Text], CheckpointId, InputPins)
routeIdentity result session indices = do
  phases <- J.withObject "e2e result" (\fields ->
    fields J..: "phases" >>= mapM (J.withObject "phase" (J..: "name"))) result
  let segments = [T.drop 8 name | name <- phases, "segment " `T.isPrefixOf` name]
  unless (not (null segments) && length (nub segments) == length segments && length segments == length indices)
    (fail "receipt segment phases do not match its observation files")
  checkpoint <- J.withObject "emulator session" (\fields ->
    fields J..: "checkpoint" >>= J.withObject "checkpoint" (\c -> c J..: "directory")) session
  unless (not (null checkpoint)) (fail "receipt has no checkpoint identity")
  pins <- J.withObject "emulator session" (\fields ->
    fields J..: "inputs" >>= J.withObject "session inputs" (\inputs ->
      InputPins <$> inputs J..: "installed_dat" <*> inputs J..: "adjustment_nand" <*> inputs J..: "boot_rom"
        <*> inputs J..: "run_document" <*> inputs J..: "model" <*> inputs J..: "procedure")) session
  pure (segments, CheckpointId (T.pack (takeFileName checkpoint)), pins)

-- Utility ------------------------------------------------------------------------------------

writeAtomic :: FilePath -> B.ByteString -> IO ()
writeAtomic path bytes = do
  let temporary = path ++ ".tmp"
  removeIfPresent temporary
  B.writeFile temporary bytes
  renameFile temporary path

removeIfPresent :: FilePath -> IO ()
removeIfPresent path = removeFile path `catchIOError` \problem ->
  unless (isDoesNotExistError problem) (ioError problem)
