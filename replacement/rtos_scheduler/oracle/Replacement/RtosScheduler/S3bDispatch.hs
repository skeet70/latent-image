module Replacement.RtosScheduler.S3bDispatch
  ( dispatchBodySymbol
  , dispatchStop
  ) where

import Data.Word (Word32)
import qualified Replacement.RtosPlatform.Aggregate as Agg
import Replacement.RtosScheduler.S3bTally (Role (..))

-- | The linked dispatcher body that owned services call directly.
dispatchBodySymbol :: String
dispatchBodySymbol = "xm1_rtos_scheduler_save"

-- | The address at which a role's dispatcher call ends its case: the stock dispatcher entry for
-- the stock role and for an owned image patched into the stock loader, otherwise the linked
-- dispatcher body.
dispatchStop :: Bool -> Maybe [Agg.AggregateSymbol] -> Role -> Either String Word32
dispatchStop domainB symbols role = case (role, symbols) of
  (Stock, _) -> Right stockEntry
  (_, Nothing) -> Right stockEntry
  (_, Just rows) -> case [Agg.symbolAddress row | row <- rows, Agg.symbolName row == dispatchBodySymbol] of
    [address] -> Right address
    found -> Left (dispatchBodySymbol ++ " names " ++ show (length found) ++ " linked symbols")
  where
    stockEntry = if domainB then 0xd3640 else 0x43640
