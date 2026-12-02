{-# LANGUAGE OverloadedStrings #-}

module Main (main) where

import Control.Monad (forM_, unless)
import Data.Aeson (Value (..), object, (.=))
import qualified Data.Aeson as A
import qualified Data.Aeson.KeyMap as KM
import qualified Data.ByteString.Lazy as BL
import qualified Data.Text as T
import System.Directory (createDirectory)
import System.Environment (getArgs, getEnv)
import System.Exit (ExitCode (..))
import System.FilePath ((</>))
import System.Process (readProcessWithExitCode)

hit :: T.Text -> T.Text -> T.Text -> T.Text -> T.Text -> T.Text -> Value -> Value
hit site address lr sp r0 r3 observation =
  object
    [ "site" .= site, "address" .= address, "lr" .= lr, "sp" .= sp, "core" .= (0 :: Int)
    , "task" .= object ["kernel" .= String "a", "task_id" .= (3 :: Int), "kind" .= String "available"]
    , "registers" .= object ["r0" .= r0, "r3" .= r3], "memory" .= ([] :: [Value])
    , "observation" .= observation
    ]

service :: T.Text -> Value
service event = object ["event" .= event, "site" .= (0x0120b40c :: Int), "reads" .= ([] :: [Value])]

normalCall :: [Value]
normalCall =
  [ hit "service:service_0120b40c" "0x120b40c" "0x11ea5ac" "0xa41ff8" "0x1" "0x0" (service "entry")
  , hit "call-return" "0x11ea5ac" "0x11ea5ac" "0xa41ff8" "0x2" "0x0" (service "return")
  ]

action :: T.Text -> [Value] -> Value -> T.Text -> [Value]
action target calls resume result =
  hit "action-call" "0x11e8c7c" "0x700000" "0xa42000" "0x1" target Null
    : calls ++ [hit "action-resume" "0x11e8c80" "0x11e8c80" "0xa42000" result "0x0" resume]

linkedAction :: [Value] -> [Value]
linkedAction calls = action "0x11ea5a0" calls Null "0x2"

tailAction :: T.Text -> [Value]
tailAction = action "0x11ea554" [hit "service:service_0120b40c" "0x120b40c" "0x11e8c80" "0xa42000" "0x1" "0x0" (service "entry")] (service "return")

writeRole :: FilePath -> T.Text -> [Value] -> IO ()
writeRole directory role hits = do
  createDirectory directory
  BL.writeFile (directory </> "hits.jsonl") (BL.concat [A.encode h <> "\n" | h <- hits])
  BL.writeFile (directory </> "steps.json") "[]"
  BL.writeFile (directory </> "receipt.json") . A.encode $
    object ["role" .= role, "boundary" .= String "1", "outcome" .= object ["status" .= String "completed"], "provenance" .= object ["finding_count" .= (0 :: Int)]]

main :: IO ()
main = do
  args <- getArgs
  observe <- case args of
    [tool] -> pure tool
    _ -> fail "usage: observe-compare-tests PLAYBACK_ACTOR_OBSERVE"
  root <- (</> "playback-observe-compare") <$> getEnv "TEST_TMPDIR"
  createDirectory root
  let symbols = root </> "owned.symbols"
      unrelated = action "0x011eab00" [hit "service:service_0120b40c" "0x120b40c" "0x11e8c80" "0xa42000" "0x1" "0x0" (service "entry")] (service "return") "0x2"
      cases =
        [ ("tail-call", tailAction "0x2", True)
        , ("missing-call", linkedAction [], False)
        , ("extra-call", linkedAction normalCall ++ tailAction "0x2", False)
        , ("changed-service-return", tailAction "0x3", False)
        , ("unowned-tail-call", unrelated ++ tailAction "0x2", True)
        ]
  writeFile symbols "011ea554 00000010 T xm1_playback_m1_action12\n"
  writeRole (root </> "stock") "stock" (linkedAction normalCall)
  forM_ cases $ \(name, hits, equal) -> do
    let output = root </> name ++ ".json"
    writeRole (root </> name) "owned" hits
    (code, _, err) <- readProcessWithExitCode observe ["compare", root </> "stock", root </> name, symbols, output] ""
    verdict <- A.decodeFileStrict' output
    let expectedCode = if equal then ExitSuccess else ExitFailure 1
        expectedVerdict = String (if equal then "equal" else "different")
        observed = case verdict of
          Just (Object fields) -> KM.lookup "verdict" fields
          _ -> Nothing
    unless (code == expectedCode && observed == Just expectedVerdict) $
      fail (name ++ ": " ++ show (code, observed) ++ "\n" ++ err)
