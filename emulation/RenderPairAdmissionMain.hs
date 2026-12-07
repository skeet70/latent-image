{-# LANGUAGE GHC2021 #-}
{-# LANGUAGE OverloadedStrings #-}

-- | @render-pair-admission@ verifies the input identity of a render-pair role and the recorded
-- identity of its completed receipt. The stock role fresh-boots the stock X-M1 1.50 DAT alone; the
-- owned role fresh-boots a composed image.
module Main (main) where

import qualified Data.Aeson as J
import qualified Data.Aeson.Key as K
import qualified Data.Aeson.Types as J
import qualified Data.ByteString.Lazy as BL
import qualified Data.Text as T
import qualified Data.Text.Encoding as TE
import Emulation.RenderPairAdmission
import System.Directory (doesDirectoryExist)
import System.Environment (getArgs)
import System.Exit (exitFailure, exitSuccess)
import System.FilePath ((</>))
import System.IO (hPutStrLn, stderr)

data Options = Options
  { optionName :: Maybe String
  , optionRole :: Maybe String
  , optionSourceCommit :: Maybe String
  , optionHeadCommit :: Maybe String
  , optionSdk :: Maybe FilePath
  , optionFujiModPaths :: Maybe FilePath
  , optionTrajectory :: Maybe FilePath
  , optionTrajectorySha :: Maybe String
  , optionFirmware :: Maybe FilePath
  , optionNand :: Maybe FilePath
  , optionBootRom :: Maybe FilePath
  , optionRunDocument :: Maybe FilePath
  , optionBindAdmission :: Maybe FilePath
  , optionReceipt :: Maybe FilePath
  , optionComposedDatSha :: Maybe String
  , optionComposedElf :: Maybe FilePath
  , optionComposedElfSha :: Maybe String
  , optionComposedPublications :: Maybe FilePath
  , optionComposedPublicationsSha :: Maybe String
  }

emptyOptions :: Options
emptyOptions = Options Nothing Nothing Nothing Nothing Nothing Nothing Nothing Nothing Nothing Nothing
  Nothing Nothing Nothing Nothing Nothing Nothing Nothing Nothing Nothing

-- | X-M1 1.50 `FWUP0002.DAT`, the DAT the stock role boots.
stockDat :: Digest
stockDat = either error id (parseDigest "43d67afa1a2bc9ae8481bc0acf02cb085ed0f515122dcbd26addcae102cd1490")

main :: IO ()
main = do
  arguments <- getArgs
  case arguments of
    command : rest -> case command of
      "inputs" -> withExpected rest $ \expected -> verifyInputs expected >>= reportInputs expected
      "verify" -> withExpected rest $ \expected -> withReceipt rest $ \directory ->
        verifyReceipt expected directory >>= report "reuse" expected
      "bind" -> withExpected rest $ \expected -> withReceipt rest $ \directory ->
        bindReceipt expected directory >>= report "bind" expected
      _ -> usage
    [] -> usage

reportInputs :: Expected -> Either String () -> IO ()
reportInputs expected result = case result of
  Left problem -> refuse problem
  Right () -> do
    putStrLn (jsonLine
      [ ("result", J.String "inputs")
      , ("name", J.String (expectedName expected))
      , ("role", J.String (roleText (expectedRole expected)))
      , ("trajectory_sha256", J.String (digestText (expectedTrajectorySha expected)))
      ])
    exitSuccess

report :: String -> Expected -> Either String ReceiptIdentity -> IO ()
report operation expected result = case result of
  Left problem -> refuse problem
  Right identity -> do
    putStrLn (jsonLine
      [ ("result", J.String (T.pack operation))
      , ("name", J.String (expectedName expected))
      , ("role", J.String (roleText (expectedRole expected)))
      , ("trajectory_sha256", J.String (digestText (expectedTrajectorySha expected)))
      , ("checkpoint", J.String (checkpointText (identityCheckpoint identity)))
      , ("kernel_elf_sha256", J.String (digestText (identityKernelElf identity)))
      , ("observation_count", J.toJSON (identityObservationCount identity))
      , ("phases", J.toJSON (identityPhases identity))
      ])
    exitSuccess

jsonLine :: [(String, J.Value)] -> String
jsonLine fields = T.unpack (TE.decodeUtf8 (BL.toStrict (J.encode (J.object [K.fromString key J..= value | (key, value) <- fields]))))

withExpected :: [String] -> (Expected -> IO ()) -> IO ()
withExpected arguments action = case parseOptions arguments of
  Left problem -> refuse problem
  Right options -> do
    expected <- expectedFrom options
    case expected of
      Left problem -> refuse problem
      Right value -> action value

expectedFrom :: Options -> IO (Either String Expected)
expectedFrom options = do
  pins <- traverse readPins (optionBindAdmission options)
  pure $ do
    name <- required "name" (optionName options)
    roleText' <- required "role" (optionRole options)
    role <- parseRoleText roleText'
    source <- required "source-commit" (optionSourceCommit options)
    headCommit <- required "head-commit" (optionHeadCommit options)
    sdk <- required "sdk" (optionSdk options)
    paths <- required "fujimod-paths" (optionFujiModPaths options)
    trajectory <- required "trajectory" (optionTrajectory options)
    trajectorySha <- digest "trajectory-sha256" (optionTrajectorySha options)
    firmware <- required "firmware" (optionFirmware options)
    nand <- required "nand" (optionNand options)
    bootRom <- required "boot-rom" (optionBootRom options)
    runDocument <- required "run-document" (optionRunDocument options)
    boot <- case (role, optionComposedDatSha options, optionComposedElf options, optionComposedElfSha options
                 , optionComposedPublications options, optionComposedPublicationsSha options) of
      (StockRole, Nothing, Nothing, Nothing, Nothing, Nothing) -> Right (NoPushStock stockDat)
      (StockRole, _, _, _, _, _) -> Left "the stock role boots no composed image"
      (OwnedRole, Just dat, Just elf, Just elfSha, Just publications, Just publicationsSha) -> do
        datDigest <- digestValue "composed-dat-sha256" dat
        elfDigest <- digestValue "composed-elf-sha256" elfSha
        publicationsDigest <- digestValue "composed-publications-sha256" publicationsSha
        Right (ComposedImage (ComposedInputs datDigest elf elfDigest publications publicationsDigest))
      (OwnedRole, _, _, _, _, _) -> Left "the owned role needs --composed-dat-sha256, --composed-elf, --composed-elf-sha256, --composed-publications and --composed-publications-sha256"
    pure Expected
      { expectedName = T.pack name
      , expectedSourceCommit = CommitId (T.pack source)
      , expectedHeadCommit = CommitId (T.pack headCommit)
      , expectedSdk = sdk
      , expectedFujiModPaths = paths
      , expectedTrajectory = trajectory
      , expectedTrajectorySha = trajectorySha
      , expectedFirmware = firmware
      , expectedNand = nand
      , expectedBootRom = bootRom
      , expectedRunDocument = runDocument
      , expectedPins = pins
      , expectedBoot = boot
      }
 where
  required label = maybe (Left ("missing --" ++ label)) Right
  digest label = maybe (Left ("missing --" ++ label)) (either Left Right . parseDigestText)
  digestValue :: String -> String -> Either String Digest
  digestValue label value = either (Left . ((label ++ ": ") ++)) Right (parseDigestText value)
  parseDigestText :: String -> Either String Digest
  parseDigestText text = J.parseEither J.parseJSON (J.String (T.pack text))
  parseRoleText :: String -> Either String Role
  parseRoleText text = J.parseEither J.parseJSON (J.String (T.pack text))

readPins :: FilePath -> IO InputPins
readPins path = do
  directory <- doesDirectoryExist path
  let recordPath = if directory then path </> "admission.json" else path
  bytes <- BL.readFile recordPath
  case J.eitherDecode bytes of
    Left problem -> ioError (userError ("admission record: " ++ problem))
    Right value -> case J.parseEither (J.withObject "admission" (\fields -> fields J..: "inputs")) value of
      Left problem -> ioError (userError ("admission inputs: " ++ problem))
      Right pins -> pure pins

withReceipt :: [String] -> (FilePath -> IO ()) -> IO ()
withReceipt arguments action = case parseOptions arguments of
  Left problem -> refuse problem
  Right options -> maybe (refuse "missing --receipt") action (optionReceipt options)

refuse :: String -> IO a
refuse problem = do
  hPutStrLn stderr ("render-pair-admission: " ++ problem)
  exitFailure

usage :: IO a
usage = do
  hPutStrLn stderr "usage: render-pair-admission inputs|verify|bind EXPECTED [--receipt DIR]"
  hPutStrLn stderr "EXPECTED: --name --role --source-commit --head-commit --sdk --fujimod-paths --trajectory --trajectory-sha256"
  hPutStrLn stderr "          --firmware --nand --boot-rom --run-document [--bind-admission DIR]"
  hPutStrLn stderr "          owned: --composed-dat-sha256 --composed-elf --composed-elf-sha256 --composed-publications --composed-publications-sha256"
  exitFailure

parseOptions :: [String] -> Either String Options
parseOptions = go emptyOptions
 where
  go options [] = Right options
  go options ("--name" : value : rest) = go options {optionName = Just value} rest
  go options ("--role" : value : rest) = go options {optionRole = Just value} rest
  go options ("--source-commit" : value : rest) = go options {optionSourceCommit = Just value} rest
  go options ("--head-commit" : value : rest) = go options {optionHeadCommit = Just value} rest
  go options ("--sdk" : value : rest) = go options {optionSdk = Just value} rest
  go options ("--fujimod-paths" : value : rest) = go options {optionFujiModPaths = Just value} rest
  go options ("--trajectory" : value : rest) = go options {optionTrajectory = Just value} rest
  go options ("--trajectory-sha256" : value : rest) = go options {optionTrajectorySha = Just value} rest
  go options ("--firmware" : value : rest) = go options {optionFirmware = Just value} rest
  go options ("--nand" : value : rest) = go options {optionNand = Just value} rest
  go options ("--boot-rom" : value : rest) = go options {optionBootRom = Just value} rest
  go options ("--run-document" : value : rest) = go options {optionRunDocument = Just value} rest
  go options ("--bind-admission" : value : rest) = go options {optionBindAdmission = Just value} rest
  go options ("--receipt" : value : rest) = go options {optionReceipt = Just value} rest
  go options ("--composed-dat-sha256" : value : rest) = go options {optionComposedDatSha = Just value} rest
  go options ("--composed-elf" : value : rest) = go options {optionComposedElf = Just value} rest
  go options ("--composed-elf-sha256" : value : rest) = go options {optionComposedElfSha = Just value} rest
  go options ("--composed-publications" : value : rest) = go options {optionComposedPublications = Just value} rest
  go options ("--composed-publications-sha256" : value : rest) = go options {optionComposedPublicationsSha = Just value} rest
  go _ (unexpected : _) = Left ("unexpected argument " ++ unexpected)
