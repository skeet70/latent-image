{-# LANGUAGE GHC2021 #-}
{-# LANGUAGE OverloadedStrings #-}

-- | The fresh-boot no-push session (#176): a DAT booted alone, with no package and no push, its whole route observed
-- under the composed session's fixed watch with the stock settings writers. A composed pair's stock role runs it on
-- the stock DAT.
module Emulation.NoPushSession
  ( noPushSessionKind
  , noPushQualified
  , noPushFailed
  , checkNoPushResult
  ) where

import Control.Monad (unless)
import Data.Aeson (Value, withObject, (.:), (.:?))
import Data.Aeson.Types (Parser, parseEither)
import qualified Data.Text as T

-- | `e2e-result.json`'s `session`.
noPushSessionKind :: T.Text
noPushSessionKind = "fresh-boot-no-push"

-- | `e2e-result.json`'s `outcome` for a route with no problem.
noPushQualified :: T.Text
noPushQualified = "qualified-stock-route"

noPushFailed :: T.Text
noPushFailed = "failed-stock-route"

-- | RESULT, a receipt's `e2e-result.json`, is a qualified no-push route.
checkNoPushResult :: Value -> Either String ()
checkNoPushResult = parseEither $ withObject "e2e result" $ \fields -> do
  session <- fields .:? "session"
  outcome <- fields .: "outcome"
  failure <- fields .:? "trajectory_failure" :: Parser (Maybe Value)
  unless (session == Just noPushSessionKind) (fail "the receipt is not a fresh-boot no-push session")
  unless (outcome == noPushQualified && failure == Nothing) (fail "the no-push route did not qualify")
